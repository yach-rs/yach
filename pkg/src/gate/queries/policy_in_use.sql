SELECT 1 FROM gate_instances WHERE json_extract(selection_json, '$.quorum.policyId') = ?1
UNION ALL
SELECT 1 FROM ticket_stages WHERE json_extract(definition, '$.stage.stage.gate.quorum.policyId') = ?1 LIMIT 1;
