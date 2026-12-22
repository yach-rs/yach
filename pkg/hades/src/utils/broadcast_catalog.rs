/// One root broadcast domain and its declared inner wire variants.
pub struct BroadcastDomain {
    /// The root broadcast variant name.
    pub key: &'static str,
    /// The inner broadcast variant names.
    pub variants: &'static [&'static str],
}

// Keep this list in YachBroadcast order and synchronized with the inner enums.
const CATALOG: &[BroadcastDomain] = &[
    // aves
    BroadcastDomain {
        key: "Auth",
        variants: &["PairingCandidateAdded"],
    },
    // aves
    BroadcastDomain {
        key: "Config",
        variants: &["ConfigChanged"],
    },
    // corv
    BroadcastDomain {
        key: "Discuss",
        variants: &[
            "SessionConnection",
            "ServerStarted",
            "ServerStopped",
            "SessionReady",
            "SessionActivity",
            "SessionWarning",
            "McpStatus",
            "ProviderRuntimeChanged",
            "ProviderRemoved",
            "CatalogChanged",
        ],
    },
    // aves
    BroadcastDomain {
        key: "Flow",
        variants: &[
            "TriggersChanged",
            "DefinitionChanged",
            "ExecutionStatusChanged",
            "Ready",
            "Failed",
            "Succeeded",
            "Started",
            "Aborted",
        ],
    },
    // aves
    BroadcastDomain {
        key: "Machine",
        variants: &["ServerStarted", "ServerStopped", "MachineRenamed"],
    },
    // aves
    BroadcastDomain {
        key: "Coordination",
        variants: &["ServerStarted", "ServerStopped", "ChainAdvanced"],
    },
    // kea
    BroadcastDomain {
        key: "Knowledge",
        variants: &[
            "RecordsChanged",
            "CanvasDashboardCreated",
            "CanvasDashboardUpdated",
            "CanvasDashboardDeleted",
        ],
    },
    // tyto
    BroadcastDomain {
        key: "Messaging",
        variants: &["Trigger", "ChannelMessage"],
    },
    // aves_utils
    BroadcastDomain {
        key: "Subscription",
        variants: &["ServerStarted", "ServerStopped"],
    },
    BroadcastDomain {
        key: "Project",
        variants: &[
            "MachineTrustConfirmed",
            "MachineRemovalCompleted",
            "ProjectCreated",
            "ProjectRenamed",
            "ProjectChanged",
            "TicketOrderChanged",
            "GlobalCanvasChanged",
        ],
    },
    BroadcastDomain {
        key: "Gate",
        variants: &[
            "DecisionRecorded",
            "VoteRecorded",
            "EvaluationChanged",
            "PoliciesChanged",
        ],
    },
    BroadcastDomain {
        key: "Publishing",
        variants: &["OutcomeRecorded"],
    },
    BroadcastDomain {
        key: "Ticket",
        variants: &[
            "TicketCreated",
            "TicketChanged",
            "BuildRunChanged",
            "SessionChanged",
            "TicketTagsChanged",
        ],
    },
    BroadcastDomain {
        key: "Task",
        variants: &["TasksChanged", "SchemasChanged"],
    },
    BroadcastDomain {
        key: "Documents",
        variants: &["DocumentsChanged", "WorkbookCatalogChanged"],
    },
    BroadcastDomain {
        key: "Reviews",
        variants: &["ReviewsChanged", "SchemasChanged"],
    },
    BroadcastDomain {
        key: "User",
        variants: &[
            "StateChanged",
            "StickyNotesChanged",
            "SavedResponsesChanged",
            "UnlockChanged",
        ],
    },
    BroadcastDomain {
        key: "Enclave",
        variants: &["RootStateChanged", "TrustChanged"],
    },
    // aves: TasksBroadcast is empty.
    BroadcastDomain {
        key: "Scripts",
        variants: &[],
    },
    BroadcastDomain {
        key: "Workshop",
        variants: &["Permissions", "Trials", "Work", "Links", "Suggestions", "Drafts"],
    },
];

/// Returns the declared broadcast domains in stable root-enum order.
pub fn broadcast_catalog() -> &'static [BroadcastDomain] {
    CATALOG
}

/// Checks whether the exact domain and variant pair is declared.
pub fn is_declared_broadcast(domain: &str, variant: &str) -> bool {
    CATALOG
        .iter()
        .any(|entry| entry.key == domain && entry.variants.contains(&variant))
}
