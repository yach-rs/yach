use serde::{Deserialize, Serialize};

use aves::auth::AuthBroadcast;
use aves::config::ConfigBroadcast;
use aves::coordination::CoordinationBroadcast;
use aves::flow::FlowBroadcast;
use aves::machine::MachineBroadcast;
use aves::tasks::TasksBroadcast;
use aves_utils::SubscriptionBroadcast;
use corv::{DebateBroadcast, DiscussBroadcast};
use kea::KnowledgeBroadcast;
use tyto::{HooksBroadcast, MessagingBroadcast};

use crate::documents::DocumentsBroadcast;
use crate::enclave::EnclaveBroadcast;
use crate::gate::GateBroadcast;
use crate::project::ProjectBroadcast;
use crate::publishing::PublishingBroadcast;
use crate::reviews::ReviewBroadcast;
use crate::tasks::TaskBroadcast;
use crate::ticket::TicketBroadcast;
use crate::user::UserBroadcast;
use crate::workshop::WorkshopBroadcast;

/// Aggregate broadcast contract for Yach consumers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum YachBroadcast {
    /// Local pairing events.
    Auth(AuthBroadcast),
    /// Configuration changes.
    Config(ConfigBroadcast),
    /// Discussion and provider lifecycle events.
    Discuss(DiscussBroadcast),
    /// Flow lifecycle events.
    Flow(FlowBroadcast),
    /// Machine and peer lifecycle events.
    Machine(MachineBroadcast),
    /// Coordination server lifecycle events.
    Coordination(CoordinationBroadcast),
    /// Knowledge changes.
    Knowledge(KnowledgeBroadcast),
    /// Messaging events.
    Messaging(MessagingBroadcast),
    /// Subscription lifecycle events.
    Subscription(SubscriptionBroadcast),
    /// Project record changes.
    Project(ProjectBroadcast),
    /// Gate decisions for downstream ticket coordination.
    Gate(GateBroadcast),
    /// Publishing operation outcomes.
    Publishing(PublishingBroadcast),
    /// Durable ticket changes.
    Ticket(TicketBroadcast),
    /// Ticket stage task changes.
    Task(TaskBroadcast),
    /// Ticket document bundle changes.
    Documents(DocumentsBroadcast),
    /// Ticket review changes.
    Reviews(ReviewBroadcast),
    /// Per-user unlock changes.
    User(UserBroadcast),
    /// Local enclave root custody state changes.
    Enclave(EnclaveBroadcast),
    /// Script execution events from Aves Tasks.
    Scripts(TasksBroadcast),
    /// Workshop research, trial, and saved work changes.
    Workshop(WorkshopBroadcast),
}

impl TryFrom<YachBroadcast> for ConfigBroadcast {
    type Error = ();

    fn try_from(event: YachBroadcast) -> Result<Self, Self::Error> {
        match event {
            YachBroadcast::Config(event) => Ok(event),
            _ => Err(()),
        }
    }
}

impl From<ConfigBroadcast> for YachBroadcast {
    fn from(event: ConfigBroadcast) -> Self {
        Self::Config(event)
    }
}

impl From<DiscussBroadcast> for YachBroadcast {
    fn from(event: DiscussBroadcast) -> Self {
        Self::Discuss(event)
    }
}

impl TryFrom<YachBroadcast> for DiscussBroadcast {
    type Error = ();

    fn try_from(event: YachBroadcast) -> Result<Self, Self::Error> {
        match event {
            YachBroadcast::Discuss(event) => Ok(event),
            _ => Err(()),
        }
    }
}

impl From<DebateBroadcast> for YachBroadcast {
    fn from(event: DebateBroadcast) -> Self {
        match event {}
    }
}

impl From<FlowBroadcast> for YachBroadcast {
    fn from(event: FlowBroadcast) -> Self {
        Self::Flow(event)
    }
}

impl TryFrom<YachBroadcast> for FlowBroadcast {
    type Error = ();

    fn try_from(event: YachBroadcast) -> Result<Self, Self::Error> {
        match event {
            YachBroadcast::Flow(event) => Ok(event),
            _ => Err(()),
        }
    }
}

impl From<MachineBroadcast> for YachBroadcast {
    fn from(event: MachineBroadcast) -> Self {
        Self::Machine(event)
    }
}

impl From<CoordinationBroadcast> for YachBroadcast {
    fn from(event: CoordinationBroadcast) -> Self {
        Self::Coordination(event)
    }
}

impl From<KnowledgeBroadcast> for YachBroadcast {
    fn from(event: KnowledgeBroadcast) -> Self {
        Self::Knowledge(event)
    }
}

impl From<MessagingBroadcast> for YachBroadcast {
    fn from(event: MessagingBroadcast) -> Self {
        Self::Messaging(event)
    }
}

impl From<HooksBroadcast> for YachBroadcast {
    fn from(event: HooksBroadcast) -> Self {
        match event {}
    }
}

impl From<SubscriptionBroadcast> for YachBroadcast {
    fn from(event: SubscriptionBroadcast) -> Self {
        Self::Subscription(event)
    }
}

impl From<ProjectBroadcast> for YachBroadcast {
    fn from(event: ProjectBroadcast) -> Self {
        Self::Project(event)
    }
}

impl From<GateBroadcast> for YachBroadcast {
    fn from(event: GateBroadcast) -> Self {
        Self::Gate(event)
    }
}

impl From<PublishingBroadcast> for YachBroadcast {
    fn from(event: PublishingBroadcast) -> Self {
        Self::Publishing(event)
    }
}

impl From<TicketBroadcast> for YachBroadcast {
    fn from(event: TicketBroadcast) -> Self {
        Self::Ticket(event)
    }
}

impl From<TaskBroadcast> for YachBroadcast {
    fn from(event: TaskBroadcast) -> Self {
        Self::Task(event)
    }
}

impl From<DocumentsBroadcast> for YachBroadcast {
    fn from(event: DocumentsBroadcast) -> Self {
        Self::Documents(event)
    }
}

impl From<ReviewBroadcast> for YachBroadcast {
    fn from(event: ReviewBroadcast) -> Self {
        Self::Reviews(event)
    }
}

impl From<TasksBroadcast> for YachBroadcast {
    fn from(event: TasksBroadcast) -> Self {
        Self::Scripts(event)
    }
}

impl From<UserBroadcast> for YachBroadcast {
    fn from(event: UserBroadcast) -> Self {
        Self::User(event)
    }
}

impl From<EnclaveBroadcast> for YachBroadcast {
    fn from(event: EnclaveBroadcast) -> Self {
        Self::Enclave(event)
    }
}

impl From<WorkshopBroadcast> for YachBroadcast {
    fn from(event: WorkshopBroadcast) -> Self {
        Self::Workshop(event)
    }
}
