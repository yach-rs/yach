INSERT OR IGNORE INTO remote_build_journal (
    run_id, role, state, ticket_id, stage_number, build_work_item_id, build_name,
    steps, answers, requester_kind, requester_session_id, source_machine,
    workspace_identity, target_machine, authority_machine, delegation_id, execution_id,
    admission_state, handoff_state, staged_length, created_at, updated_at, progress_at
) VALUES (
    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
    ?18, ?19, 0, ?20, ?20, ?20
);
