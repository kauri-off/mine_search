use std::{net::SocketAddrV4, sync::Mutex, time::Duration};

use proto::worker::{
    AdvancedProbeResult, AdvancedProbeTask, RefreshProbePermissionsTask, ServerCommand,
    server_command,
};
use tokio::{sync::oneshot, time::timeout};
use tonic::Status;
use uuid::Uuid;
use worker::probe_profiles::MinecraftProfile;

use super::{CommandSender, SEND_TIMEOUT};

const REPLY_TIMEOUT: Duration = Duration::from_secs(15);

pub struct AdvancedSession {
    pub supports_permission_refresh: bool,
    commands: CommandSender,
    state: Mutex<SessionState>,
}

#[derive(Default)]
struct SessionState {
    closed: bool,
    pending: Option<PendingCheck>,
}

struct PendingCheck {
    request_id: String,
    reply: oneshot::Sender<AdvancedProbeResult>,
}

struct PendingGuard<'a> {
    session: &'a AdvancedSession,
    request_id: &'a str,
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        self.session.take_pending(self.request_id);
    }
}

fn disconnected() -> Status {
    Status::unavailable("worker disconnected or reconnected during Advanced checks")
}

impl AdvancedSession {
    pub(super) fn new(commands: CommandSender, supports_permission_refresh: bool) -> Self {
        Self {
            supports_permission_refresh,
            commands,
            state: Mutex::default(),
        }
    }

    pub(super) fn close(&self) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        state.pending = None;
    }

    fn take_pending(&self, request_id: &str) -> Option<PendingCheck> {
        self.state
            .lock()
            .unwrap()
            .pending
            .take_if(|pending| pending.request_id == request_id)
    }

    pub(super) fn complete(&self, result: AdvancedProbeResult) {
        if let Some(pending) = self.take_pending(&result.request_id) {
            let _ = pending.reply.send(result);
        }
    }

    pub async fn check(
        &self,
        addr: SocketAddrV4,
        [known, fresh]: &[MinecraftProfile; 2],
    ) -> Result<AdvancedProbeResult, Status> {
        self.run(|request_id| {
            server_command::Cmd::AdvancedProbe(AdvancedProbeTask {
                request_id,
                ip: addr.ip().to_string(),
                port: addr.port().into(),
                known_profile: Some(known.to_wire()),
                fresh_profile: Some(fresh.to_wire()),
            })
        })
        .await
    }

    pub async fn refresh_permissions(
        &self,
        addr: SocketAddrV4,
        profiles: &[MinecraftProfile],
    ) -> Result<AdvancedProbeResult, Status> {
        if !self.supports_permission_refresh {
            return Err(Status::failed_precondition(
                "selected worker does not support permission refresh",
            ));
        }
        self.run(|request_id| {
            server_command::Cmd::RefreshProbePermissions(RefreshProbePermissionsTask {
                request_id,
                ip: addr.ip().to_string(),
                port: addr.port().into(),
                profiles: profiles.iter().map(MinecraftProfile::to_wire).collect(),
            })
        })
        .await
    }

    async fn run(
        &self,
        command: impl FnOnce(String) -> server_command::Cmd,
    ) -> Result<AdvancedProbeResult, Status> {
        let request_id = Uuid::new_v4().to_string();
        let (reply, mut response) = oneshot::channel();
        {
            let mut state = self.state.lock().unwrap();
            if state.closed {
                return Err(disconnected());
            }
            if state.pending.is_some() {
                return Err(Status::resource_exhausted(
                    "worker already has an Advanced check",
                ));
            }
            state.pending = Some(PendingCheck {
                request_id: request_id.clone(),
                reply,
            });
        }
        let _pending = PendingGuard {
            session: self,
            request_id: &request_id,
        };
        let command = command(request_id.clone());
        let permit = tokio::select! {
            biased;
            result = &mut response => return result.map_err(|_| disconnected()),
            reserved = timeout(SEND_TIMEOUT, self.commands.reserve()) => reserved
                .map_err(|_| Status::unavailable("worker is not accepting commands"))?
                .map_err(|_| disconnected())?,
        };
        {
            let state = self.state.lock().unwrap();
            if state.closed {
                return Err(disconnected());
            }
            permit.send(Ok(ServerCommand { cmd: Some(command) }));
        }
        timeout(REPLY_TIMEOUT, response)
            .await
            .map_err(|_| {
                Status::deadline_exceeded("worker timed out returning an Advanced result")
            })?
            .map_err(|_| disconnected())
    }
}

#[cfg(test)]
mod tests {
    use futures::poll;
    use tokio::{sync::mpsc, time::advance};
    use tonic::Code;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn cancellation_and_timeouts_clear_the_request_and_ignore_late_replies() {
        let (tx, mut commands) = mpsc::channel(1);
        let session = AdvancedSession::new(tx, false);
        let addr = "192.0.1.2:25565".parse().unwrap();
        // let profiles = &SYNTHETIC_PROFILES;
        let profiles = 
    [
        MinecraftProfile::new(
            "MineSearchKnown",
            Uuid::from_u128(0x1553e2f8_8d66_3c59_9297_b9c9b45c8d06),
        ),
        MinecraftProfile::new(
            "MineSearchFresh",
            Uuid::from_u128(0x31ac7755_b384_3286_84f4_524147335052),
        ),
    ];
        let mut cancelled = Box::pin(session.check(addr, &profiles));
        assert!(poll!(&mut cancelled).is_pending());
        let Some(server_command::Cmd::AdvancedProbe(first)) =
            commands.try_recv().unwrap().unwrap().cmd
        else {
            panic!("expected Advanced command");
        };
        drop(cancelled);
        assert!(session.state.lock().unwrap().pending.is_none());

        let mut expired = Box::pin(session.check(addr, &profiles));
        assert!(poll!(&mut expired).is_pending());
        let Some(server_command::Cmd::AdvancedProbe(second)) =
            commands.try_recv().unwrap().unwrap().cmd
        else {
            panic!("expected Advanced command");
        };
        advance(REPLY_TIMEOUT).await;
        assert_eq!(expired.await.unwrap_err().code(), Code::DeadlineExceeded);
        assert!(session.state.lock().unwrap().pending.is_none());

        let mut active = Box::pin(session.check(addr, &profiles));
        assert!(poll!(&mut active).is_pending());
        let Some(server_command::Cmd::AdvancedProbe(third)) =
            commands.try_recv().unwrap().unwrap().cmd
        else {
            panic!("expected Advanced command");
        };
        for request_id in [first.request_id, second.request_id] {
            session.complete(AdvancedProbeResult {
                request_id,
                result: None,
            });
        }
        assert!(poll!(&mut active).is_pending());
        session.complete(AdvancedProbeResult {
            request_id: third.request_id.clone(),
            result: None,
        });
        assert_eq!(active.await.unwrap().request_id, third.request_id);
    }
}
