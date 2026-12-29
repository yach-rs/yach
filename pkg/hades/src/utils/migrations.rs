use std::path::Path;

use aves::utils::database::{DatabaseError, Migration, MigrationRunner};

use super::database::open_local_db;

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "tasks",
        sql: include_str!("../../../migrations/0001_tasks.sql"),
    },
    Migration {
        version: 2,
        name: "permission_sets",
        sql: include_str!("../../../migrations/0002_permission_sets.sql"),
    },
    Migration {
        version: 3,
        name: "session_tracker",
        sql: include_str!("../../../migrations/0003_session_tracker.sql"),
    },
    Migration {
        version: 4,
        name: "flow_completion",
        sql: include_str!("../../../migrations/0004_flow_completion.sql"),
    },
    Migration {
        version: 5,
        name: "job_records",
        sql: include_str!("../../../migrations/0005_job_records.sql"),
    },
    Migration {
        version: 6,
        name: "workspace_roots",
        sql: include_str!("../../../migrations/0006_workspace_roots.sql"),
    },
    Migration {
        version: 7,
        name: "job_record_root_scope",
        sql: include_str!("../../../migrations/0007_job_record_root_scope.sql"),
    },
    Migration {
        version: 8,
        name: "workspace_intent_identity",
        sql: include_str!("../../../migrations/0008_workspace_intent_identity.sql"),
    },
    Migration {
        version: 9,
        name: "workspace_checkpoints",
        sql: include_str!("../../../migrations/0009_workspace_checkpoints.sql"),
    },
    Migration {
        version: 10,
        name: "projects",
        sql: include_str!("../../../migrations/0010_projects.sql"),
    },
    Migration {
        version: 11,
        name: "gate_decisions",
        sql: include_str!("../../../migrations/0011_gate_decisions.sql"),
    },
    Migration {
        version: 12,
        name: "workspace_intent_cancel_mode",
        sql: include_str!("../../../migrations/0012_workspace_intent_cancel_mode.sql"),
    },
    Migration {
        version: 13,
        name: "project_slots_permissions",
        sql: include_str!("../../../migrations/0013_project_slots_permissions.sql"),
    },
    Migration {
        version: 14,
        name: "project_canvas_scripts",
        sql: include_str!("../../../migrations/0014_canvas_scripts.sql"),
    },
    Migration {
        version: 15,
        name: "tickets",
        sql: include_str!("../../../migrations/0015_tickets.sql"),
    },
    Migration {
        version: 16,
        name: "interactive_sessions",
        sql: include_str!("../../../migrations/0016_interactive_sessions.sql"),
    },
    Migration {
        version: 17,
        name: "stage_launches",
        sql: include_str!("../../../migrations/0017_stage_launches.sql"),
    },
    Migration {
        version: 18,
        name: "sequence_state",
        sql: include_str!("../../../migrations/0018_sequence_state.sql"),
    },
    Migration {
        version: 19,
        name: "settle",
        sql: include_str!("../../../migrations/0019_settle.sql"),
    },
    Migration {
        version: 20,
        name: "opening_effect",
        sql: include_str!("../../../migrations/0020_opening_effect.sql"),
    },
    Migration {
        version: 21,
        name: "ticket_shape_history",
        sql: include_str!("../../../migrations/0021_ticket_shape_history.sql"),
    },
    Migration {
        version: 22,
        name: "ticket_values",
        sql: include_str!("../../../migrations/0022_ticket_values.sql"),
    },
    Migration {
        version: 23,
        name: "handoff_attempts",
        sql: include_str!("../../../migrations/0023_handoff_attempts.sql"),
    },
    Migration {
        version: 24,
        name: "user_state",
        sql: include_str!("../../../migrations/0024_user.sql"),
    },
    Migration {
        version: 27,
        name: "project_slot_values",
        sql: include_str!("../../../migrations/0027_project_slot_values.sql"),
    },
    Migration {
        version: 28,
        name: "project_comparison_base",
        sql: include_str!("../../../migrations/0028_project_comparison_base.sql"),
    },
    Migration {
        version: 29,
        name: "project_tasks",
        sql: include_str!("../../../migrations/0029_project_tasks.sql"),
    },
    Migration {
        version: 30,
        name: "project_caches",
        sql: include_str!("../../../migrations/0030_project_caches.sql"),
    },
    Migration {
        version: 31,
        name: "project_machine_kind",
        sql: include_str!("../../../migrations/0031_project_machine_kind.sql"),
    },
    Migration {
        version: 32,
        name: "workspace_intent_project",
        sql: include_str!("../../../migrations/0032_workspace_intent_project.sql"),
    },
    Migration {
        version: 33,
        name: "capability_composition",
        sql: include_str!("../../../migrations/0033_capability_composition.sql"),
    },
    Migration {
        version: 34,
        name: "ticket_creation_key",
        sql: include_str!("../../../migrations/0034_ticket_creation_key.sql"),
    },
    Migration {
        version: 35,
        name: "project_sonya_sessions",
        sql: include_str!("../../../migrations/0035_sonya_sessions.sql"),
    },
    Migration {
        version: 36,
        name: "workspace_intent_team",
        sql: include_str!("../../../migrations/0036_workspace_intent_team.sql"),
    },
    Migration {
        version: 41,
        name: "execution_ownership",
        sql: include_str!("../../../migrations/0041_execution_ownership.sql"),
    },
    Migration {
        version: 42,
        name: "ticket_landing_disposition",
        sql: include_str!("../../../migrations/0042_ticket_landing_disposition.sql"),
    },
    Migration {
        version: 43,
        name: "execution_landing",
        sql: include_str!("../../../migrations/0043_execution_landing.sql"),
    },
    Migration {
        version: 44,
        name: "stage_placement",
        sql: include_str!("../../../migrations/0044_stage_placement.sql"),
    },
    Migration {
        version: 46,
        name: "gate_decisions_v2",
        sql: include_str!("../../../migrations/0046_gate_decisions_v2.sql"),
    },
    Migration {
        version: 47,
        name: "landing_record_freeze",
        sql: include_str!("../../../migrations/0047_landing_record_freeze.sql"),
    },
    Migration {
        version: 48,
        name: "project_local_bindings",
        sql: include_str!("../../../migrations/0048_project_local_bindings.sql"),
    },
    Migration {
        version: 49,
        name: "landing_record_association",
        sql: include_str!("../../../migrations/0049_landing_record_association.sql"),
    },
    Migration {
        version: 50,
        name: "project_schema_history",
        sql: include_str!("../../../migrations/0050_project_schema_history.sql"),
    },
    Migration {
        version: 51,
        name: "delegations",
        sql: include_str!("../../../migrations/0051_delegations.sql"),
    },
    Migration {
        version: 53,
        name: "record_recipients",
        sql: include_str!("../../../migrations/0053_record_recipients.sql"),
    },
    Migration {
        version: 55,
        name: "sonya_authority_requests",
        sql: include_str!("../../../migrations/0055_sonya_authority_requests.sql"),
    },
    Migration {
        version: 56,
        name: "record_coverage",
        sql: include_str!("../../../migrations/0056_record_coverage.sql"),
    },
    Migration {
        version: 57,
        name: "delegation_results",
        sql: include_str!("../../../migrations/0057_delegation_results.sql"),
    },
    Migration {
        version: 58,
        name: "ticket_stage_delegation",
        sql: include_str!("../../../migrations/0058_ticket_stage_delegation.sql"),
    },
    Migration {
        version: 59,
        name: "project_known_base",
        sql: include_str!("../../../migrations/0059_project_known_base.sql"),
    },
    Migration {
        version: 60,
        name: "removed_machines",
        sql: include_str!("../../../migrations/0060_removed_machines.sql"),
    },
    Migration {
        version: 61,
        name: "machine_removal_outbox",
        sql: include_str!("../../../migrations/0061_machine_removal_outbox.sql"),
    },
    Migration {
        version: 62,
        name: "task_placement",
        sql: include_str!("../../../migrations/0062_task_placement.sql"),
    },
    Migration {
        version: 63,
        name: "rotation_outbox",
        sql: include_str!("../../../migrations/0063_rotation_outbox.sql"),
    },
    Migration {
        version: 64,
        name: "delegated_sessions",
        sql: include_str!("../../../migrations/0064_delegated_sessions.sql"),
    },
    Migration {
        version: 65,
        name: "gate_decision_signers",
        sql: include_str!("../../../migrations/0065_gate_decision_signers.sql"),
    },
    Migration {
        version: 66,
        name: "publishing",
        sql: include_str!("../../../migrations/0066_publishing.sql"),
    },
    Migration {
        version: 67,
        name: "gate_quorum",
        sql: include_str!("../../../migrations/0067_gate_quorum.sql"),
    },
    Migration {
        version: 68,
        name: "system_task_purpose",
        sql: include_str!("../../../migrations/0068_system_task_purpose.sql"),
    },
    Migration {
        version: 69,
        name: "workshop",
        sql: include_str!("../../../migrations/0069_workshop.sql"),
    },
    Migration {
        version: 70,
        name: "researcher_sessions",
        sql: include_str!("../../../migrations/0070_researcher_sessions.sql"),
    },
    Migration {
        version: 71,
        name: "publication_pins",
        sql: include_str!("../../../migrations/0071_publication_pins.sql"),
    },
    Migration {
        version: 72,
        name: "project_logo",
        sql: include_str!("../../../migrations/0072_project_logo.sql"),
    },
    Migration {
        version: 73,
        name: "ticket_arrangement",
        sql: include_str!("../../../migrations/0073_ticket_arrangement.sql"),
    },
    Migration {
        version: 74,
        name: "ticket_work_instruction",
        sql: include_str!("../../../migrations/0074_ticket_work_instruction.sql"),
    },
    Migration {
        version: 75,
        name: "interactive_instruction_state",
        sql: include_str!("../../../migrations/0075_interactive_instruction_state.sql"),
    },
    Migration {
        version: 76,
        name: "sharing_pairing",
        sql: include_str!("../../../migrations/0076_sharing_pairing.sql"),
    },
    Migration {
        version: 77,
        name: "project_collective_bindings",
        sql: include_str!("../../../migrations/0077_project_collective_bindings.sql"),
    },
    Migration {
        version: 78,
        name: "sharing_invitations",
        sql: include_str!("../../../migrations/0078_sharing_invitations.sql"),
    },
    Migration {
        version: 79,
        name: "received_stories",
        sql: include_str!("../../../migrations/0079_received_stories.sql"),
    },
    Migration {
        version: 80,
        name: "execution_chain_effects",
        sql: include_str!("../../../migrations/0080_execution_chain_effects.sql"),
    },
    Migration {
        version: 81,
        name: "publishing_shared_intents",
        sql: include_str!("../../../migrations/0081_publishing_shared_intents.sql"),
    },
    Migration {
        version: 82,
        name: "authority_submissions",
        sql: include_str!("../../../migrations/0082_authority_submissions.sql"),
    },
    Migration {
        version: 83,
        name: "received_story_notices",
        sql: include_str!("../../../migrations/0083_received_story_notices.sql"),
    },
    Migration {
        version: 84,
        name: "gate_instances_conversation",
        sql: include_str!("../../../migrations/0084_gate_instances_conversation.sql"),
    },
    Migration {
        version: 85,
        name: "sonya_scope_sessions",
        sql: include_str!("../../../migrations/0085_sonya_scope_sessions.sql"),
    },
    Migration {
        version: 86,
        name: "ticket_reconciliation_briefs",
        sql: include_str!("../../../migrations/0086_ticket_reconciliation_briefs.sql"),
    },
    Migration {
        version: 87,
        name: "native_changes_canvas",
        sql: include_str!("../../../migrations/0087_native_changes_canvas.sql"),
    },
    Migration {
        version: 88,
        name: "workshop_stage_sets",
        sql: include_str!("../../../migrations/0088_workshop_stage_sets.sql"),
    },
    Migration {
        version: 89,
        name: "ticket_archives",
        sql: include_str!("../../../migrations/0089_ticket_archives.sql"),
    },
    Migration {
        version: 90,
        name: "responses",
        sql: include_str!("../../../migrations/0090_responses.sql"),
    },
    Migration {
        version: 91,
        name: "ticket_stage_display_names",
        sql: include_str!("../../../migrations/0091_ticket_stage_display_names.sql"),
    },
    Migration {
        version: 92,
        name: "workshop_without_intents",
        sql: include_str!("../../../migrations/0092_workshop_without_intents.sql"),
    },
    Migration {
        version: 93,
        name: "workshop_researcher_per_colour",
        sql: include_str!("../../../migrations/0093_workshop_researcher_per_colour.sql"),
    },
    Migration {
        version: 94,
        name: "todo_domain",
        sql: include_str!("../../../migrations/0094_todo_domain.sql"),
    },
    Migration {
        version: 95,
        name: "workspace_setup",
        sql: include_str!("../../../migrations/0095_workspace_setup.sql"),
    },
    Migration {
        version: 96,
        name: "workshop_work_item_state",
        sql: include_str!("../../../migrations/0096_workshop_work_item_state.sql"),
    },
    Migration {
        version: 97,
        name: "response_description",
        sql: include_str!("../../../migrations/0097_response_description.sql"),
    },
    Migration {
        version: 98,
        name: "documents_domain",
        sql: include_str!("../../../migrations/0098_documents_domain.sql"),
    },
    Migration {
        version: 99,
        name: "project_vault_and_gap_dismissals",
        sql: include_str!("../../../migrations/0099_project_vault_and_gap_dismissals.sql"),
    },
    Migration {
        version: 100,
        name: "remove_document_filing",
        sql: include_str!("../../../migrations/0100_remove_document_filing.sql"),
    },
    Migration {
        version: 101,
        name: "context_tab_cleanup",
        sql: include_str!("../../../migrations/0101_context_tab_cleanup.sql"),
    },
    Migration {
        version: 102,
        name: "workbooks_without_sets",
        sql: include_str!("../../../migrations/0102_workbooks_without_sets.sql"),
    },
    Migration {
        version: 103,
        name: "project_workbooks",
        sql: include_str!("../../../migrations/0103_project_workbooks.sql"),
    },
    Migration {
        version: 104,
        name: "project_logo_blob",
        sql: include_str!("../../../migrations/0104_project_logo_blob.sql"),
    },
    Migration {
        version: 105,
        name: "ticket_closed_at",
        sql: include_str!("../../../migrations/0105_ticket_closed_at.sql"),
    },
    Migration {
        version: 106,
        name: "project_ticket_order",
        sql: include_str!("../../../migrations/0106_project_ticket_order.sql"),
    },
    Migration {
        version: 107,
        name: "reviews",
        sql: include_str!("../../../migrations/0107_reviews.sql"),
    },
    Migration {
        version: 108,
        name: "build_runs",
        sql: include_str!("../../../migrations/0108_build_runs.sql"),
    },
    Migration {
        version: 109,
        name: "builds_without_scope",
        sql: include_str!("../../../migrations/0109_builds_without_scope.sql"),
    },
    Migration {
        version: 110,
        name: "sticky_notes",
        sql: include_str!("../../../migrations/0109_sticky_notes.sql"),
    },
    Migration {
        version: 111,
        name: "ticket_tags",
        sql: include_str!("../../../migrations/0111_ticket_tags.sql"),
    },
    Migration {
        version: 112,
        name: "review_phase",
        sql: include_str!("../../../migrations/0112_review_phase.sql"),
    },
    Migration {
        version: 113,
        name: "review_schemas",
        sql: include_str!("../../../migrations/0113_review_schemas.sql"),
    },
    Migration {
        version: 114,
        name: "task_cancellation",
        sql: include_str!("../../../migrations/0114_task_cancellation.sql"),
    },
    Migration {
        version: 115,
        name: "review_verification",
        sql: include_str!("../../../migrations/0115_review_verification.sql"),
    },
    Migration {
        version: 116,
        name: "review_trees",
        sql: include_str!("../../../migrations/0116_review_trees.sql"),
    },
    Migration {
        version: 117,
        name: "review_adoptions",
        sql: include_str!("../../../migrations/0117_review_adoptions.sql"),
    },
    Migration {
        version: 118,
        name: "review_schema_timestamps",
        sql: include_str!("../../../migrations/0118_review_schema_timestamps.sql"),
    },
    Migration {
        version: 119,
        name: "remove_publishing_profiles",
        sql: include_str!("../../../migrations/0119_remove_publishing_profiles.sql"),
    },
    Migration {
        version: 120,
        name: "interactive_initial_prompt",
        sql: include_str!("../../../migrations/0120_interactive_initial_prompt.sql"),
    },
    Migration {
        version: 121,
        name: "delegated_instruction_state",
        sql: include_str!("../../../migrations/0121_delegated_instruction_state.sql"),
    },
    Migration {
        version: 122,
        name: "merge_back",
        sql: include_str!("../../../migrations/0122_merge_back.sql"),
    },
    Migration {
        version: 123,
        name: "project_commit_instructions",
        sql: include_str!("../../../migrations/0123_project_commit_instructions.sql"),
    },
    Migration {
        version: 124,
        name: "review_finalization_message",
        sql: include_str!("../../../migrations/0124_review_finalization_message.sql"),
    },
    Migration {
        version: 125,
        name: "build_session",
        sql: include_str!("../../../migrations/0125_build_session.sql"),
    },
    Migration {
        version: 126,
        name: "ticket_workbook_gallery",
        sql: include_str!("../../../migrations/0126_ticket_workbook_gallery.sql"),
    },
    Migration {
        version: 127,
        name: "merge_back_automated_session",
        sql: include_str!("../../../migrations/0127_merge_back_automated_session.sql"),
    },
    Migration {
        version: 128,
        name: "task_captures",
        sql: include_str!("../../../migrations/0128_task_captures.sql"),
    },
    Migration {
        version: 129,
        name: "permission_sets",
        sql: include_str!("../../../migrations/0129_permission_sets.sql"),
    },
    Migration {
        version: 130,
        name: "drop_legacy_permissions",
        sql: include_str!("../../../migrations/0130_drop_legacy_permissions.sql"),
    },
    Migration {
        version: 131,
        name: "ticket_bundle_slot_marked",
        sql: include_str!("../../../migrations/0131_ticket_bundle_slot_marked.sql"),
    },
    Migration {
        version: 132,
        name: "workspace_intent_phase_branch",
        sql: include_str!("../../../migrations/0132_workspace_intent_phase_branch.sql"),
    },
    Migration {
        version: 133,
        name: "ticket_archive_artifacts",
        sql: include_str!("../../../migrations/0133_ticket_archive_artifacts.sql"),
    },
    Migration {
        version: 134,
        name: "preserved_source_staging",
        sql: include_str!("../../../migrations/0134_preserved_source_staging.sql"),
    },
    Migration {
        version: 135,
        name: "received_changes",
        sql: include_str!("../../../migrations/0135_received_changes.sql"),
    },
    Migration {
        version: 136,
        name: "workshop_direct_briefs",
        sql: include_str!("../../../migrations/0136_workshop_direct_briefs.sql"),
    },
    Migration {
        version: 137,
        name: "ticket_history_import",
        sql: include_str!("../../../migrations/0137_ticket_history_import.sql"),
    },
    Migration {
        version: 138,
        name: "profile_import_ledger",
        sql: include_str!("../../../migrations/0138_profile_import_ledger.sql"),
    },
    Migration {
        version: 139,
        name: "routine_event_selector",
        sql: include_str!("../../../migrations/0139_routine_event_selector.sql"),
    },
    Migration {
        version: 140,
        name: "project_archive",
        sql: include_str!("../../../migrations/0140_project_archive.sql"),
    },
    Migration {
        version: 141,
        name: "gate_debate_bindings",
        sql: include_str!("../../../migrations/0141_gate_debate_bindings.sql"),
    },
    Migration {
        version: 142,
        name: "remote_builds",
        sql: include_str!("../../../migrations/0142_remote_builds.sql"),
    },
    Migration {
        version: 143,
        name: "ticket_file_reviews",
        sql: include_str!("../../../migrations/0143_ticket_file_reviews.sql"),
    },
    Migration {
        version: 144,
        name: "received_reviews",
        sql: include_str!("../../../migrations/0144_received_reviews.sql"),
    },
    Migration {
        version: 145,
        name: "workspace_cleanup",
        sql: include_str!("../../../migrations/0145_workspace_cleanup.sql"),
    },
    Migration {
        version: 146,
        name: "routine_sources",
        sql: include_str!("../../../migrations/0146_routine_sources.sql"),
    },
    Migration {
        version: 147,
        name: "global_task_schemas",
        sql: include_str!("../../../migrations/0147_global_task_schemas.sql"),
    },
];

pub(crate) async fn apply_all_migrations(config_dir: &Path) -> Result<(), DatabaseError> {
    let database = open_local_db(config_dir).await?;
    MigrationRunner::new("__yach_migrations", MIGRATIONS)
        .apply(&database)
        .await?;
    Ok(())
}

#[cfg(test)]
pub(crate) async fn apply_migrations_before_routine_sources(config_dir: &Path) -> Result<(), DatabaseError> {
    let database = open_local_db(config_dir).await?;
    let end = MIGRATIONS
        .iter()
        .position(|migration| migration.name == "routine_sources")
        .unwrap();
    MigrationRunner::new("__yach_migrations", &MIGRATIONS[..end])
        .apply(&database)
        .await?;
    Ok(())
}
