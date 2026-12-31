//! The RemoteAdmin override password: `PermissionsHandler.OverrideEnabled` and
//! `PlayerAuthenticationManager.CmdHandlePasswordAuthentication`.
use super::*;
use crate::{server_logs::{Module, Type}, HashMap};
use hmac::{Hmac, Mac};
use sha2::Digest;
use std::time::{Duration, Instant};

/// `_passwordCooldown` after every attempt, in seconds.
const COOLDOWN: f32 = 1.8;
/// More failures than this block the player until RemoteAdmin access is granted.
const ATTEMPTS: u32 = 2;
/// Whoever connects again gets new attempts, but only so many in this time.
const GUESSES: u32 = 9;
const GUESS_TIME: Duration = Duration::from_secs(15 * 60);

/// Wrong passwords by the user ID or, without one that can be trusted, by the address.
#[derive(Default)]
pub(crate) struct Guesses(HashMap<String, (u32, Instant)>);
impl Guesses {
    fn too_many(&mut self, who: &str) -> bool {
        self.0.retain(|_, (_, first)| first.elapsed() < GUESS_TIME);
        self.0.get(who).is_some_and(|(count, _)| *count >= GUESSES)
    }
    fn wrong(&mut self, who: String) {
        self.0.entry(who).or_insert((0, Instant::now())).0 += 1;
    }
}

/// The parameters of `CmdHandlePasswordAuthentication`.
pub struct Login {
    pub salt: Option<String>,
    pub signature: Option<Vec<u8>>,
    pub ecdh: Option<String>,
}

/// `DerivePassword`: PBKDF2 over HMAC-SHA1, 1600 rounds and 512 bytes.
fn derive(password: &str, server_salt: &str, client_salt: &str) -> [u8; 512] {
    let salt = sha2::Sha512::digest(format!("{server_salt}/{client_salt}"));
    let mut key = [0; 512];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password.as_bytes(), &salt, 1600, &mut key);
    key
}
/// `Sha.Sha512Hmac`.
fn mac(key: &[u8], text: &str) -> Hmac<sha2::Sha512> {
    <Hmac<sha2::Sha512> as Mac>::new_from_slice(key).expect("HMAC takes any key").chain_update(text)
}

/// `PermissionsHandler.OverrideEnabled`, or why the password is refused.
fn enabled(password: &str, verified: bool) -> std::result::Result<bool, &'static str> {
    if password.is_empty() || password == "none" {
        return Ok(false);
    }
    Err(if verified {
        "Password authentication is disabled for verified servers."
    } else if password.encode_utf16().count() < 8 {
        "because it's too short."
    } else if password.to_lowercase() == password || password.to_uppercase() == password {
        "because it must contain mixed case chars."
    } else if password.chars().all(char::is_alphabetic) {
        "because it must contain digit or special symbol."
    } else {
        return Ok(true);
    })
}

impl World {
    pub(super) fn password_enabled(&self) -> bool {
        enabled(&self.permissions.override_password, self.auth.verified()).unwrap_or_else(|reason| {
            tracing::info!("Override password refused, {reason}");
            false
        })
    }
    /// `QueryProcessor.Start` publishes whether the password can be used.
    pub(super) fn publish_password(&mut self, n: u32) {
        let enabled = self.password_enabled();
        if self.get::<QueryProcessor>(n, 9).is_some_and(|q| q.password != enabled) {
            self.edit::<QueryProcessor>(n, 9, 1).password = enabled;
        }
    }
    /// The host's `OverridePasswordEnabled`, which decides for everybody.
    pub(crate) fn password_authentication(&self) -> bool {
        self.host.and_then(|host| self.get::<QueryProcessor>(host, 9)).is_some_and(|q| q.password)
    }

    pub(super) fn password_login(&mut self, srv: &mut Server, n: u32, login: Login) {
        let session = self.sessions.get_mut(&n).unwrap();
        let conn = session.conn;
        let refusal = if session.password_attempts > ATTEMPTS {
            Some("Limit of RA password auth attempts exceeded.")
        } else if session.password_cooldown > 0. {
            Some("Please wait before trying to use password again!")
        } else {
            session.password_cooldown = COOLDOWN;
            None
        };
        if let Some(text) = refusal {
            return self.game_console(srv, n, text, "red");
        }
        if !self.password_authentication() {
            return self.game_console(srv, n, "Password authentication is disabled on this server!", "red");
        }
        let (Some(salt), Some(signature)) = (login.salt, login.signature) else {
            return self.game_console(srv, n, "Invalid password auth request - null parameters.", "red");
        };
        // .NET's `$` also accepts one trailing line feed.
        let plain = salt.strip_suffix('\n').unwrap_or(&salt);
        if plain.len() != 32 || !plain.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return self.game_console(srv, n, "Invalid password auth request - invalid client salt.", "red");
        }
        let online = self.auth.config.online_mode;
        let signed = if online {
            let Some(_) = &self.sessions[&n].user else {
                return self.game_console(srv, n, "Can't process password auth request - not authenticated while server is in online mode.", "red");
            };
            self.get::<PlayerAuthenticationManager>(n, 7).and_then(|p| p.user_id.0.clone()).unwrap_or_default()
        } else {
            let Some(key) = login.ecdh else {
                return self.game_console(srv, n, "Can't process password auth request - ecdhPublicKey is null in offline mode.", "red");
            };
            key
        };
        let who = if online {
            self.sessions[&n].user.clone()
        } else {
            srv.connection(conn).map(|c| c.address())
        }
        .unwrap_or_default();
        if self.guesses.too_many(&who) {
            return self.game_console(srv, n, "Too many wrong passwords. Try again later.", "red");
        }
        let server_salt = self
            .host
            .and_then(|host| self.get::<EncryptedChannelManager>(host, 8))
            .and_then(|e| e.random.0.clone())
            .unwrap_or_default();
        let key = derive(&self.permissions.override_password, &server_salt, &salt);
        if mac(&key, &signed).verify_slice(&signature).is_err() {
            self.sessions.get_mut(&n).unwrap().password_attempts += 1;
            self.guesses.wrong(who);
            let text = format!("{} attempted to use an invalid RemoteAdmin override password.", self.logged_name(n));
            tracing::warn!("{text}");
            self.log(Module::Permissions, Type::ConnectionUpdate, &text);
            target(srv, n, 7, wire::INVALID_PASSWORD, &[]);
            return;
        }
        if !online {
            // ServerProcessExchange keeps the first key; a bad one throws, which disconnects.
            let session = self.sessions.get_mut(&n).unwrap();
            let exchange = session.exchange.get_or_insert_with(Challenge::new);
            if session.channel.key.is_none() {
                let Ok(shared) = exchange.derive(&signed) else {
                    srv.disconnect(conn);
                    return;
                };
                session.channel.key = Some(shared);
            }
            let public = exchange.public_pem();
            let mut body = NetworkWriter::new();
            body.write_string(Some(&public)).unwrap();
            body.write_bytes_and_size(Some(&mac(&key, &public).finalize().into_bytes())).unwrap();
            target(srv, n, 7, wire::FINISH_EXCHANGE, body.as_slice());
        }
        self.assign_password_group(srv, n);
    }

    /// `AssignPasswordOverrideGroup`.
    fn assign_password_group(&mut self, srv: &mut Server, n: u32) {
        let role = self.permissions.override_role.clone();
        if !self.password_enabled() || self.permissions.named(&role).is_none() {
            const MISSING: &str = "Non-existing group is assigned for override password!";
            tracing::error!("{MISSING}");
            return self.game_console(srv, n, MISSING, "red");
        }
        let text = format!("{} used a valid RemoteAdmin override password.", self.logged_name(n));
        tracing::warn!("{text}");
        self.log(Module::Permissions, Type::ConnectionUpdate, &text);
        self.sessions.get_mut(&n).unwrap().group_override = Some(role);
        if self.local_group(srv, n, false, false).0 {
            self.finalize_group(srv, n);
            self.tell_group(srv, n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Lobby;
    use sl_config::YamlConfig;

    const PASSWORD: &str = "Correct-Horse9";
    const SALT: &str = "abcdefghijklmnopqrstuvwxyz012345";

    #[test]
    fn password_rules() {
        assert_eq!(enabled("none", true), Ok(false));
        assert_eq!(enabled(PASSWORD, false), Ok(true));
        for (password, verified) in [(PASSWORD, true), ("Sh0rt-A", false), ("lower-case9", false), ("OnlyLetters", false)] {
            assert!(enabled(password, verified).is_err(), "{password}");
        }
    }

    #[test]
    fn derivation_is_pbkdf2_with_sha1() {
        // RFC 6070, the vector with 4096 rounds.
        let mut key = [0; 20];
        pbkdf2::pbkdf2_hmac::<sha1::Sha1>(b"password", b"salt", 4096, &mut key);
        assert_eq!(key[..4], [0x4b, 0x00, 0x79, 0x01]);
        assert_ne!(derive(PASSWORD, "a", SALT), derive(PASSWORD, "b", SALT));
    }

    async fn lobby() -> (Lobby, u32) {
        let mut l = Lobby::new(1, Default::default()).await;
        let n = l.players[0];
        l.world.permissions = crate::permissions::Permissions::load(&YamlConfig::from_text(&format!(
            "override_password: {PASSWORD}\nRoles: [owner]\nowner_badge: Owner\nowner_color: red\nPermissions:\n - KickingAndShortTermBanning: [owner]"
        )));
        l.world.spawn_host(&mut l.server);
        (l, n)
    }
    fn login(l: &mut Lobby, n: u32, password: &str, client: &Challenge) {
        let server = l.world.get::<EncryptedChannelManager>(l.world.host.unwrap(), 8).unwrap().random.0.clone().unwrap();
        let ecdh = client.public_pem();
        let signature = mac(&derive(password, &server, SALT), &ecdh).finalize().into_bytes().to_vec();
        let login = Login { salt: Some(SALT.into()), signature: Some(signature), ecdh: Some(ecdh) };
        l.world.password_login(&mut l.server, n, login);
    }

    #[tokio::test]
    async fn the_offline_password_grants_the_role_and_an_encrypted_channel() {
        let (mut l, n) = lobby().await;
        assert!(l.world.password_authentication());
        let client = Challenge::new();
        login(&mut l, n, "Wrong-Horse9", &client);
        let s = &l.world.sessions[&n];
        assert!(s.channel.key.is_none() && s.permissions == 0 && s.password_attempts == 1);
        // The next one has to wait for the cooldown.
        login(&mut l, n, PASSWORD, &client);
        assert_eq!(l.world.sessions[&n].permissions, 0);
        l.world.sessions.get_mut(&n).unwrap().password_cooldown = 0.;
        login(&mut l, n, PASSWORD, &client);
        let s = &l.world.sessions[&n];
        assert!(permissions::access(s.permissions).0);
        assert_eq!(s.password_attempts, 0);
        let server = s.exchange.as_ref().unwrap().public_pem();
        assert_eq!(s.channel.key, client.derive(&server).ok());
        assert_eq!(l.world.get::<ServerRoles>(n, 0).unwrap().text.0.as_deref(), Some("Owner"));
    }

    #[tokio::test]
    async fn three_wrong_passwords_block_the_player() {
        let (mut l, n) = lobby().await;
        let client = Challenge::new();
        for password in ["Wrong-Horse1", "Wrong-Horse2", "Wrong-Horse3", PASSWORD] {
            l.world.sessions.get_mut(&n).unwrap().password_cooldown = 0.;
            login(&mut l, n, password, &client);
        }
        let s = &l.world.sessions[&n];
        assert_eq!((s.password_attempts, s.permissions), (3, 0));
    }

    #[tokio::test]
    async fn connecting_again_does_not_help_guessing() {
        let (mut l, n) = lobby().await;
        let client = Challenge::new();
        let again = |l: &mut Lobby, password: &str| {
            let s = l.world.sessions.get_mut(&n).unwrap();
            (s.password_cooldown, s.password_attempts) = (0., 0);
            login(l, n, password, &client);
            l.world.sessions[&n].permissions != 0
        };
        for _ in 0..GUESSES {
            assert!(!again(&mut l, "Wrong-Horse1"));
        }
        assert!(!again(&mut l, PASSWORD));
        assert_eq!(l.world.guesses.0.values().map(|g| g.0).collect::<Vec<_>>(), [GUESSES]);
        // Others are not affected, and neither is he after a while.
        assert!(!l.world.guesses.too_many("192.0.2.77"));
        l.world.guesses = Guesses::default();
        assert!(again(&mut l, PASSWORD));
    }
}
