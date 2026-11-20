use std::path::Path;

use aves::utils::database::{DatabaseError, Migration, MigrationRunner};

use super::database::open_local_db;

const MIGRATIONS: [Migration; 77] = [
    Migration {
        version: 1,
        name: "tasks",
        sql: include_str!("../../migrations/0001_tasks.sql"),
    },
    Migration {
        version: 2,
        name: "permission_sets",
        sql: include_str!("../../migrations/0002_permission_sets.sql"),
    },
    Migration {
        version: 3,
        name: "session_tracker",
        sql: include_str!("../../migrations/0003_session_tracker.sql"),
    },
    Migration {
        version: 4,
        name: "flow_completion",
        sql: include_str!("../../migrations/0004_flow_completion.sql"),
    },
    Migration {
        version: 5,
        name: "job_records",
        sql: include_str!("../../migrations/0005_job_records.sql"),
    },
    Migration {
        version: 6,
        name: "workspace_roots",
        sql: include_str!("../../migrations/0006_workspace_roots.sql"),
    },
    Migration {
        version: 7,
        name: "job_record_root_scope",
        sql: include_str!("../../migrations/0007_job_record_root_scope.sql"),
    },
    Migration {
        version: 8,
        name: "workspace_intent_identity",
        sql: include_str!("../../migrations/0008_workspace_intent_identity.sql"),
    },
    Migration {
        version: 9,
        name: "workspace_checkpoints",
        sql: include_str!("../../migrations/0009_workspace_checkpoints.sql"),
    },
    Migration {
        version: 10,
        name: "projects",
        sql: include_str!("../../migrations/0010_projects.sql"),
    },
    Migration {
        version: 11,
        name: "gate_decisions",
        sql: include_str!("../../migrations/0011_gate_decisions.sql"),
    },
    Migration {
        version: 12,
        name: "workspace_intent_cancel_mode",
        sql: include_str!("../../migrations/0012_workspace_intent_cancel_mode.sql"),
    },
    Migration {
        version: 13,
        name: "project_slots_permissions",
        sql: include_str!("../../migrations/0013_project_slots_permissions.sql"),
    },
    Migration {
        version: 14,
        name: "project_canvas_scripts",
        sql: include_str!("../../migrations/0014_canvas_scripts.sql"),
    },
    Migration {
        version: 15,
        name: "tickets",
        sql: include_str!("../../migrations/0015_tickets.sql"),
    },
    Migration {
        version: 16,
        name: "interactive_sessions",
        sql: include_str!("../../migrations/0016_interactive_sessions.sql"),
    },
    Migration {
        version: 17,
        name: "stage_launches",
        sql: include_str!("../../migrations/0017_stage_launches.sql"),
    },
    Migration {
        version: 18,
        name: "sequence_state",
        sql: include_str!("../../migrations/0018_sequence_state.sql"),
    },
    Migration {
        version: 19,
        name: "settle",
        sql: include_str!("../../migrations/0019_settle.sql"),
    },
    Migration {
        version: 20,
        name: "opening_effect",
        sql: include_str!("../../migrations/0020_opening_effect.sql"),
    },
    Migration {
        version: 21,
        name: "ticket_shape_history",
        sql: include_str!("../../migrations/0021_ticket_shape_history.sql"),
    },
    Migration {
        version: 22,
        name: "ticket_values",
        sql: include_str!("../../migrations/0022_ticket_values.sql"),
    },
    Migration {
        version: 23,
        name: "handoff_attempts",
        sql: include_str!("../../migrations/0023_handoff_attempts.sql"),
    },
    Migration {
        version: 24,
        name: "user_state",
        sql: include_str!("../../migrations/0024_user.sql"),
    },
    Migration {
        version: 27,
        name: "project_slot_values",
        sql: include_str!("../../migrations/0027_project_slot_values.sql"),
    },
    Migration {
        version: 28,
        name: "project_comparison_base",
        sql: include_str!("../../migrations/0028_project_comparison_base.sql"),
    },
    Migration {
        version: 29,
        name: "project_tasks",
        sql: include_str!("../../migrations/0029_project_tasks.sql"),
    },
    Migration {
        version: 30,
        name: "project_caches",
        sql: include_str!("../../migrations/0030_project_caches.sql"),
    },
    Migration {
        version: 31,
        name: "project_machine_kind",
        sql: include_str!("../../migrations/0031_project_machine_kind.sql"),
    },
    Migration {
        version: 32,
        name: "workspace_intent_project",
        sql: include_str!("../../migrations/0032_workspace_intent_project.sql"),
    },
    Migration {
        version: 33,
        name: "capability_composition",
        sql: include_str!("../../migrations/0033_capability_composition.sql"),
    },
    Migration {
        version: 34,
        name: "ticket_creation_key",
        sql: include_str!("../../migrations/0034_ticket_creation_key.sql"),
    },
    Migration {
        version: 35,
        name: "project_sonya_sessions",
        sql: include_str!("../../migrations/0035_sonya_sessions.sql"),
    },
    Migration {
        version: 36,
        name: "workspace_intent_team",
        sql: include_str!("../../migrations/0036_workspace_intent_team.sql"),
    },
    Migration {
        version: 41,
        name: "execution_ownership",
        sql: include_str!("../../migrations/0041_execution_ownership.sql"),
    },
    Migration {
        version: 42,
        name: "ticket_landing_disposition",
        sql: include_str!("../../migrations/0042_ticket_landing_disposition.sql"),
    },
    Migration {
        version: 43,
        name: "execution_landing",
        sql: include_str!("../../migrations/0043_execution_landing.sql"),
    },
    Migration {
        version: 44,
        name: "stage_placement",
        sql: include_str!("../../migrations/0044_stage_placement.sql"),
    },
    Migration {
        version: 46,
        name: "gate_decisions_v2",
        sql: include_str!("../../migrations/0046_gate_decisions_v2.sql"),
    },
    Migration {
        version: 47,
        name: "landing_record_freeze",
        sql: include_str!("../../migrations/0047_landing_record_freeze.sql"),
    },
    Migration {
        version: 48,
        name: "project_local_bindings",
        sql: include_str!("../../migrations/0048_project_local_bindings.sql"),
    },
    Migration {
        version: 49,
        name: "landing_record_association",
        sql: include_str!("../../migrations/0049_landing_record_association.sql"),
    },
    Migration {
        version: 50,
        name: "project_schema_history",
        sql: include_str!("../../migrations/0050_project_schema_history.sql"),
    },
    Migration {
        version: 51,
        name: "delegations",
        sql: include_str!("../../migrations/0051_delegations.sql"),
    },
    Migration {
        version: 53,
        name: "record_recipients",
        sql: include_str!("../../migrations/0053_record_recipients.sql"),
    },
    Migration {
        version: 55,
        name: "sonya_authority_requests",
        sql: include_str!("../../migrations/0055_sonya_authority_requests.sql"),
    },
    Migration {
        version: 56,
        name: "record_coverage",
        sql: include_str!("../../migrations/0056_record_coverage.sql"),
    },
    Migration {
        version: 57,
        name: "delegation_results",
        sql: include_str!("../../migrations/0057_delegation_results.sql"),
    },
    Migration {
        version: 58,
        name: "ticket_stage_delegation",
        sql: include_str!("../../migrations/0058_ticket_stage_delegation.sql"),
    },
    Migration {
        version: 59,
        name: "project_known_base",
        sql: include_str!("../../migrations/0059_project_known_base.sql"),
    },
    Migration {
        version: 60,
        name: "removed_machines",
        sql: include_str!("../../migrations/0060_removed_machines.sql"),
    },
    Migration {
        version: 61,
        name: "machine_removal_outbox",
        sql: include_str!("../../migrations/0061_machine_removal_outbox.sql"),
    },
    Migration {
        version: 62,
        name: "task_placement",
        sql: include_str!("../../migrations/0062_task_placement.sql"),
    },
    Migration {
        version: 63,
        name: "rotation_outbox",
        sql: include_str!("../../migrations/0063_rotation_outbox.sql"),
    },
    Migration {
        version: 64,
        name: "delegated_sessions",
        sql: include_str!("../../migrations/0064_delegated_sessions.sql"),
    },
    Migration {
        version: 65,
        name: "gate_decision_signers",
        sql: include_str!("../../migrations/0065_gate_decision_signers.sql"),
    },
    Migration {
        version: 66,
        name: "publishing",
        sql: include_str!("../../migrations/0066_publishing.sql"),
    },
    Migration {
        version: 67,
        name: "gate_quorum",
        sql: include_str!("../../migrations/0067_gate_quorum.sql"),
    },
    Migration {
        version: 68,
        name: "system_task_purpose",
        sql: include_str!("../../migrations/0068_system_task_purpose.sql"),
    },
    Migration {
        version: 69,
        name: "workshop",
        sql: include_str!("../../migrations/0069_workshop.sql"),
    },
    Migration {
        version: 70,
        name: "researcher_sessions",
        sql: include_str!("../../migrations/0070_researcher_sessions.sql"),
    },
    Migration {
        version: 71,
        name: "publication_pins",
        sql: include_str!("../../migrations/0071_publication_pins.sql"),
    },
    Migration {
        version: 72,
        name: "project_logo",
        sql: include_str!("../../migrations/0072_project_logo.sql"),
    },
    Migration {
        version: 73,
        name: "ticket_arrangement",
        sql: include_str!("../../migrations/0073_ticket_arrangement.sql"),
    },
    Migration {
        version: 74,
        name: "ticket_work_instruction",
        sql: include_str!("../../migrations/0074_ticket_work_instruction.sql"),
    },
    Migration {
        version: 75,
        name: "interactive_instruction_state",
        sql: include_str!("../../migrations/0075_interactive_instruction_state.sql"),
    },
    Migration {
        version: 76,
        name: "sharing_pairing",
        sql: include_str!("../../migrations/0076_sharing_pairing.sql"),
    },
    Migration {
        version: 77,
        name: "project_collective_bindings",
        sql: include_str!("../../migrations/0077_project_collective_bindings.sql"),
    },
    Migration {
        version: 78,
        name: "sharing_invitations",
        sql: include_str!("../../migrations/0078_sharing_invitations.sql"),
    },
    Migration {
        version: 79,
        name: "received_stories",
        sql: include_str!("../../migrations/0079_received_stories.sql"),
    },
    Migration {
        version: 80,
        name: "execution_chain_effects",
        sql: include_str!("../../migrations/0080_execution_chain_effects.sql"),
    },
    Migration {
        version: 81,
        name: "publishing_shared_intents",
        sql: include_str!("../../migrations/0081_publishing_shared_intents.sql"),
    },
    Migration {
        version: 82,
        name: "authority_submissions",
        sql: include_str!("../../migrations/0082_authority_submissions.sql"),
    },
    Migration {
        version: 83,
        name: "received_story_notices",
        sql: include_str!("../../migrations/0083_received_story_notices.sql"),
    },
    Migration {
        version: 84,
        name: "gate_instances_conversation",
        sql: include_str!("../../migrations/0084_gate_instances_conversation.sql"),
    },
    Migration {
        version: 85,
        name: "sonya_scope_sessions",
        sql: include_str!("../../migrations/0085_sonya_scope_sessions.sql"),
    },
    Migration {
        version: 86,
        name: "ticket_reconciliation_briefs",
        sql: include_str!("../../migrations/0086_ticket_reconciliation_briefs.sql"),
    },
];

pub(crate) async fn apply_all_migrations(config_dir: &Path) -> Result<(), DatabaseError> {
    let database = open_local_db(config_dir).await?;
    MigrationRunner::new("__yach_migrations", &MIGRATIONS)
        .apply(&database)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use aves::utils::database::connect_database;
    use tempfile::tempdir;

    use super::apply_all_migrations;
    use crate::utils::database::open_local_db;

    #[tokio::test]
    async fn migrations_create_schema_in_order_and_reopening_is_a_noop() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        {
            let database = open_local_db(directory.path()).await.unwrap();
            let connection = connect_database(&database).await.unwrap();
            connection
                .execute(
                    "INSERT INTO tasks (id, name, state) VALUES (?1, ?2, ?3)",
                    ("task-1", "First task", "pending"),
                )
                .await
                .unwrap();
        }

        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut tasks = connection
            .query("SELECT id, name, state FROM tasks", ())
            .await
            .unwrap();
        let task = tasks.next().await.unwrap().unwrap();
        assert_eq!(task.get::<String>(0).unwrap(), "task-1");
        assert_eq!(task.get::<String>(1).unwrap(), "First task");
        assert_eq!(task.get::<String>(2).unwrap(), "pending");
        assert!(tasks.next().await.unwrap().is_none());

        let mut versions = connection
            .query("SELECT version, name FROM __yach_migrations", ())
            .await
            .unwrap();
        let expected = [
            (1, "tasks"),
            (2, "permission_sets"),
            (3, "session_tracker"),
            (4, "flow_completion"),
            (5, "job_records"),
            (6, "workspace_roots"),
            (7, "job_record_root_scope"),
            (8, "workspace_intent_identity"),
            (9, "workspace_checkpoints"),
            (10, "projects"),
            (11, "gate_decisions"),
            (12, "workspace_intent_cancel_mode"),
            (13, "project_slots_permissions"),
            (14, "project_canvas_scripts"),
            (15, "tickets"),
            (16, "interactive_sessions"),
            (17, "stage_launches"),
            (18, "sequence_state"),
            (19, "settle"),
            (20, "opening_effect"),
            (21, "ticket_shape_history"),
            (22, "ticket_values"),
            (23, "handoff_attempts"),
            (24, "user_state"),
            (27, "project_slot_values"),
            (28, "project_comparison_base"),
            (29, "project_tasks"),
            (30, "project_caches"),
            (31, "project_machine_kind"),
            (32, "workspace_intent_project"),
            (33, "capability_composition"),
            (34, "ticket_creation_key"),
            (35, "project_sonya_sessions"),
            (36, "workspace_intent_team"),
            (41, "execution_ownership"),
            (42, "ticket_landing_disposition"),
            (43, "execution_landing"),
            (44, "stage_placement"),
            (46, "gate_decisions_v2"),
            (47, "landing_record_freeze"),
            (48, "project_local_bindings"),
            (49, "landing_record_association"),
            (50, "project_schema_history"),
            (51, "delegations"),
            (53, "record_recipients"),
            (55, "sonya_authority_requests"),
            (56, "record_coverage"),
            (57, "delegation_results"),
            (58, "ticket_stage_delegation"),
            (59, "project_known_base"),
            (60, "removed_machines"),
            (61, "machine_removal_outbox"),
            (62, "task_placement"),
            (63, "rotation_outbox"),
            (64, "delegated_sessions"),
            (65, "gate_decision_signers"),
            (66, "publishing"),
            (67, "gate_quorum"),
            (68, "system_task_purpose"),
            (69, "workshop"),
            (70, "researcher_sessions"),
            (71, "publication_pins"),
            (72, "project_logo"),
            (73, "ticket_arrangement"),
            (74, "ticket_work_instruction"),
            (75, "interactive_instruction_state"),
            (76, "sharing_pairing"),
            (77, "project_collective_bindings"),
            (78, "sharing_invitations"),
            (79, "received_stories"),
            (80, "execution_chain_effects"),
            (81, "publishing_shared_intents"),
            (82, "authority_submissions"),
            (83, "received_story_notices"),
            (84, "gate_instances_conversation"),
            (85, "sonya_scope_sessions"),
            (86, "ticket_reconciliation_briefs"),
        ];
        for (expected_version, expected_name) in expected {
            let version = versions.next().await.unwrap().unwrap();
            assert_eq!(version.get::<i64>(0).unwrap(), expected_version);
            assert_eq!(version.get::<String>(1).unwrap(), expected_name);
        }
        assert!(versions.next().await.unwrap().is_none());
    }
}
