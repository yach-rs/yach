use serde::{Deserialize, Serialize};

use aves::config::ConfigBroadcast;
use aves::flow::FlowBroadcast;
use aves::tasks::TasksBroadcast;
use corv::DiscussBroadcast;
use kea::KnowledgeBroadcast;
use tyto::MessagingBroadcast;

/// Aggregate broadcast contract for Yach consumers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum YachBroadcast {
    /// Configuration changes.
    Config(ConfigBroadcast),
    /// Discussion and provider lifecycle events.
    Discuss(DiscussBroadcast),
    /// Flow lifecycle events.
    Flow(FlowBroadcast),
    /// Knowledge changes.
    Knowledge(KnowledgeBroadcast),
    /// Messaging events.
    Messaging(MessagingBroadcast),
    /// Script execution events from Aves Tasks.
    Scripts(TasksBroadcast),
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

impl From<FlowBroadcast> for YachBroadcast {
    fn from(event: FlowBroadcast) -> Self {
        Self::Flow(event)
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

impl From<TasksBroadcast> for YachBroadcast {
    fn from(event: TasksBroadcast) -> Self {
        Self::Scripts(event)
    }
}
