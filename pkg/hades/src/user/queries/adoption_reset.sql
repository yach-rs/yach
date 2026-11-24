DELETE FROM ticket_stage_launches;
DELETE FROM ticket_interactive_sessions;
DELETE FROM ticket_reopen_sources;
DELETE FROM ticket_stage_sequence_state;
DELETE FROM ticket_stage_settle;
DELETE FROM ticket_decision_delivery;
DELETE FROM ticket_interrupted_runs;
DELETE FROM ticket_shape_history;
DELETE FROM ticket_values;
DELETE FROM ticket_landing_dispositions;
DELETE FROM todo_dependencies;
DELETE FROM todo_todos;
DELETE FROM todo_stage_plans;
DELETE FROM ticket_stages;
DELETE FROM sonya_scope_sessions WHERE scope_kind = 'ticket';
DELETE FROM ticket_reconciliation_briefs;
DELETE FROM ticket_document_versions;
DELETE FROM ticket_documents;
DELETE FROM ticket_bundle_slots;
DELETE FROM ticket_bundle_pins;
DELETE FROM tickets;
DELETE FROM gate_decisions;
DELETE FROM job_record_recipients;
DELETE FROM job_record_coverage;
DELETE FROM workspace_finished_evidence;
DELETE FROM job_records;
DELETE FROM delegated_sessions;
DROP TRIGGER project_delegation_no_delete;
DELETE FROM project_delegations;
CREATE TRIGGER project_delegation_no_delete
BEFORE DELETE ON project_delegations
BEGIN
    SELECT RAISE(ABORT, 'immutable delegation');
END;
