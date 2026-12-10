//! Client-neutral destinations carried by ordinary Markdown links.

use std::fmt::{self, Display, Formatter};
use std::str::FromStr;

use crate::ticket::TicketId;
use crate::user::WorkshopRoom;

/// A destination within Yach. Ticket identifiers in links are nonempty ASCII
/// letters, digits, hyphens or underscores.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum YachLink {
    /// Open the ticket's page.
    Ticket(TicketId),
    /// Open the ticket's conversation.
    TicketConversation(TicketId),
    /// Open a Workshop room.
    WorkshopRoom(WorkshopRoom),
}

/// The input is not a supported, well-formed Yach destination.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidYachLink;

impl FromStr for YachLink {
    type Err = InvalidYachLink;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let path = input.strip_prefix("yach://").ok_or(InvalidYachLink)?;
        let parts: Vec<_> = path.split('/').collect();
        let ticket = |id: &str| {
            (!id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
            .then(|| TicketId(id.to_owned()))
            .ok_or(InvalidYachLink)
        };
        match parts.as_slice() {
            ["ticket", id] => Ok(Self::Ticket(ticket(id)?)),
            ["ticket", id, "chat"] => Ok(Self::TicketConversation(ticket(id)?)),
            ["workshop", room] => Ok(Self::WorkshopRoom(match *room {
                "stages" => WorkshopRoom::Stages,
                "tasks" => WorkshopRoom::Tasks,
                "build" => WorkshopRoom::Build,
                "context" => WorkshopRoom::Context,
                "terrain" => WorkshopRoom::Terrain,
                _ => return Err(InvalidYachLink),
            })),
            _ => Err(InvalidYachLink),
        }
    }
}

impl Display for YachLink {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ticket(id) => write!(f, "yach://ticket/{}", id.0),
            Self::TicketConversation(id) => write!(f, "yach://ticket/{}/chat", id.0),
            Self::WorkshopRoom(room) => f.write_str(match room {
                WorkshopRoom::Stages => "yach://workshop/stages",
                WorkshopRoom::Tasks => "yach://workshop/tasks",
                WorkshopRoom::Build => "yach://workshop/build",
                WorkshopRoom::Context => "yach://workshop/context",
                WorkshopRoom::Terrain => "yach://workshop/terrain",
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{TicketId, WorkshopRoom, YachLink};

    #[test]
    fn destinations_round_trip() {
        let links = [
            YachLink::Ticket(TicketId("ticket-1".into())),
            YachLink::TicketConversation(TicketId("ticket-1".into())),
            YachLink::WorkshopRoom(WorkshopRoom::Stages),
            YachLink::WorkshopRoom(WorkshopRoom::Tasks),
            YachLink::WorkshopRoom(WorkshopRoom::Build),
            YachLink::WorkshopRoom(WorkshopRoom::Context),
            YachLink::WorkshopRoom(WorkshopRoom::Terrain),
        ];
        for link in links {
            assert_eq!(link.to_string().parse::<YachLink>(), Ok(link));
        }
    }

    #[test]
    fn malformed_links_are_not_destinations() {
        for input in [
            "",
            "https://ticket/1",
            "yach://ticket",
            "yach://ticket/",
            "yach://ticket/a/chat/extra",
            "yach://ticket/a?query",
            "yach://ticket/a#fragment",
            "yach://ticket/a%2Fb",
            "yach://ticket/a/b",
            "yach://workshop",
            "yach://workshop/app",
            "yach://workshop/tasks/",
            "yach://other/a",
        ] {
            assert!(input.parse::<YachLink>().is_err(), "{input}");
        }
    }
}
