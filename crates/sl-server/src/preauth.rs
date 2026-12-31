//! Connection request loop (`LiteNetLib4MirrorServer.ConnectionRequestLoop` +
//! `CustomLiteNetLib4MirrorTransport.ProcessConnectionRequest`) and the fixed-tick
//! rate limit clearer, on their own task like the C# request thread.
use crate::shared::{Hooks, Shared};
use sl_auth::keys::CentralKey;
use sl_auth::preauth::{Decision, PreauthConfig, Preauthenticator, RequestCtx};
use sl_netlib::{ConnectionRequest, NetHandle};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// How often the limits are looked after when nobody joins. `FixedUpdate` does it fifty times a second, for limits that
/// last a second and more.
const LOOK: Duration = Duration::from_millis(500);

pub enum PreauthMsg {
    Request(ConnectionRequest),
    /// `CustomLiteNetLib4MirrorTransport.DelayConnections`.
    SetDelayConnections(bool),
    /// Config reload (`ReloadGameConfigs` / `ReloadChallengeOptions`).
    Reload(PreauthConfig),
    /// `VerificationChallenge` and `VerificationResponse`.
    Challenge(String, String),
}

pub fn spawn(cfg: PreauthConfig, shared: Arc<Shared>, key: Arc<CentralKey>, net: NetHandle) -> mpsc::UnboundedSender<PreauthMsg> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let hooks = Hooks(shared.clone());
        let mut pre = Preauthenticator::new(cfg, shared.preauth.clone(), key);
        let mut last = Instant::now();
        loop {
            let msg = tokio::time::timeout(LOOK, rx.recv()).await;
            // Whoever joins now meets the limits as they are by now.
            pre.tick(last.elapsed().as_secs_f32(), &hooks);
            last = Instant::now();
            if let Ok(msg) = msg {
                match msg {
                    None => break,
                    Some(PreauthMsg::Request(req)) => {
                        let pending = net.pending_requests();
                        let ctx = RequestCtx {
                            addr: req.addr,
                            data: &req.data,
                            // Those the game has not seen yet take a slot, too.
                            connected_peers: net.connected_count(),
                            pending_requests: pending,
                        };
                        match pre.process(&ctx, &hooks) {
                            Decision::Accept(Some(acc)) => match acc.real_ip {
                                Some(ip) => {
                                    if let Some(peer) = net.accept(req.id) {
                                        shared.preauth.real_ip_addresses.insert(peer, ip);
                                    }
                                }
                                None => _ = net.accept(req.id),
                            },
                            Decision::Accept(None) => _ = net.accept(req.id),
                            Decision::Reject(d) => net.reject(req.id, d),
                            Decision::RejectForce(d) => net.reject_force(req.id, d),
                        }
                    }
                    Some(PreauthMsg::SetDelayConnections(v)) => pre.set_delay_connections(v, &hooks),
                    Some(PreauthMsg::Reload(c)) => pre.cfg = c,
                    Some(PreauthMsg::Challenge(challenge, response)) => {
                        pre.verification_challenge = Some(challenge);
                        pre.verification_response = Some(response);
                    }
                }
            }
        }
    });
    tx
}
