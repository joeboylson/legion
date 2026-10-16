//! Who an action may say it's from, by where it came in. legiond decides
//! this, not the envelope: a web page can't claim to be the command line.

use legion_proto::{Actor, ActorKind, Via};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listener {
    /// legiond's Unix socket: the command line, the app's own window and Legion's tools.
    Socket,
    /// The local web address a browser tab uses.
    Web,
}

/// What a client on the socket may say it is.
const SOCKET_VIAS: [Via; 3] = [Via::Cli, Via::App, Via::Mcp];

/// The actor an action is taken as: anything through the web address is the
/// admin from the web; on the socket the client says its `via` and whether it
/// speaks for a session. Either way it happened on `machine`.
pub fn actor_on(listener: Listener, claimed: Actor, machine: &str) -> Result<Actor, String> {
    let machine = Some(machine.to_string());
    let admin = |via: Via| Actor { kind: ActorKind::Admin, machine: machine.clone(), deployment: None, position: None, via: Some(via) };
    if listener == Listener::Web {
        return Ok(admin(Via::Web));
    }
    let via = claimed.via.clone().ok_or("say how the action was sent: actor.via is empty")?;
    if !SOCKET_VIAS.contains(&via) {
        return Err(format!("a client on legiond's socket sends via cli, app or mcp, not {via}"));
    }
    match claimed.kind {
        ActorKind::Admin => Ok(admin(via)),
        ActorKind::Session if claimed.caller().is_some() => Ok(Actor { machine: machine.clone(), ..claimed }),
        ActorKind::Session => Err("a session's action names its deployment and position".into()),
        ActorKind::Legion | ActorKind::Remote => Err("a client on legiond's socket acts as the admin or a session".into()),
    }
}

#[cfg(test)]
mod tests {
    use legion_proto::Caller;

    use super::*;

    const MACHINE: &str = "joes-mbp";

    fn session(via: Via) -> Actor {
        Actor::from_caller(Some(Caller { deployment: "d".into(), position: "builder".into() }), via)
    }

    #[test]
    fn the_web_is_always_the_admin_from_the_web() {
        [session(Via::Cli), Actor::from_caller(None, Via::Cli), Actor::legion("elsewhere")].into_iter().for_each(|claimed| {
            let actor = actor_on(Listener::Web, claimed, MACHINE).unwrap();
            assert_eq!(actor, Actor { kind: ActorKind::Admin, machine: Some(MACHINE.into()), deployment: None, position: None, via: Some(Via::Web) });
        });
    }

    #[test]
    fn on_the_socket_a_client_says_its_via_and_its_session() {
        let actor = actor_on(Listener::Socket, session(Via::Mcp), MACHINE).unwrap();
        assert_eq!((actor.kind, actor.via, actor.machine.as_deref()), (ActorKind::Session, Some(Via::Mcp), Some(MACHINE)));
        let admin = actor_on(Listener::Socket, Actor { kind: ActorKind::Admin, ..session(Via::App) }, MACHINE).unwrap();
        assert_eq!((admin.kind, admin.deployment, admin.via), (ActorKind::Admin, None, Some(Via::App)));
    }

    #[test]
    fn on_the_socket_other_vias_and_kinds_are_refused() {
        assert!(actor_on(Listener::Socket, session(Via::Web), MACHINE).unwrap_err().contains("not web"));
        assert!(actor_on(Listener::Socket, session(Via::Channel("tcp".into())), MACHINE).is_err());
        assert!(actor_on(Listener::Socket, Actor { via: None, ..session(Via::Cli) }, MACHINE).is_err());
        assert!(actor_on(Listener::Socket, Actor { position: None, ..session(Via::Cli) }, MACHINE).is_err());
        assert!(actor_on(Listener::Socket, Actor { via: Some(Via::Cli), ..Actor::legion(MACHINE) }, MACHINE).is_err());
    }
}
