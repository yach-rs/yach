INSERT INTO gate_decisions (
    id, ticket_id, stage_number, kind, signer,
    basis_ticket_id, basis_stage_number, basis_execution_id, recorded_at
)
SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9
FROM tickets AS ticket
WHERE ticket.id = ?2
  AND EXISTS (SELECT 1 FROM gate_sonya_general_authority WHERE id = 1 AND granted = 1)
  AND NOT EXISTS (
      SELECT 1 FROM gate_sonya_denials AS denial
      WHERE (denial.scope = 'project' AND denial.project_id = ticket.project_id)
         OR (denial.scope = 'ticket' AND denial.ticket_id = ?2)
         OR (denial.scope = 'flow' AND denial.ticket_id = ?2 AND denial.stage_number = ?3)
  );
