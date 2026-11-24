//! Evidence-based timing projections for completed tickets.

use std::collections::HashMap;

use aves::flow::{FlowExecutionId, FlowExecutionSnapshot, FlowTimestamp};
use chrono::{DateTime, Utc};

use super::queries::ReportRange;
use hades::gate::{GateProgress, OpeningBasis};
use hades::ticket::{CloseReason, SequenceDefinition, TicketReadView, TicketState};

#[derive(Clone, Debug)]
pub(super) struct FlowTiming {
    pub(super) started_at: Option<DateTime<Utc>>,
    pub(super) completed_at: Option<DateTime<Utc>>,
}

pub(super) enum GateRead {
    Progress(Option<Box<GateProgress>>),
    Failed,
}

pub(super) struct VelocityReport {
    pub(super) rows: Vec<VelocityRow>,
    pub(super) excluded_missing_finish: usize,
    pub(super) max_elapsed_ms: i64,
}

pub(super) struct VelocityRow {
    pub(super) title: String,
    pub(super) finished_at: DateTime<Utc>,
    pub(super) origin: Option<DateTime<Utc>>,
    pub(super) elapsed_ms: Option<i64>,
    pub(super) segments: Vec<Segment>,
    pub(super) flows_ms: Option<i64>,
    pub(super) gates_ms: Option<i64>,
    pub(super) partial: bool,
    pub(super) overlap: bool,
}

pub(super) struct Segment {
    pub(super) name: String,
    pub(super) kind: SegmentKind,
    pub(super) start_offset_ms: Option<i64>,
    pub(super) duration_ms: Option<i64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SegmentKind {
    Flow,
    GateWait,
    Unavailable,
}

/// Index retained execution timestamps without substituting missing evidence.
pub(super) fn index_executions(snapshots: &[FlowExecutionSnapshot]) -> HashMap<FlowExecutionId, FlowTiming> {
    snapshots
        .iter()
        .map(|snapshot| {
            (
                snapshot.execution_id,
                FlowTiming {
                    started_at: flow_timestamp(&snapshot.started_at),
                    completed_at: snapshot.completed_at.as_ref().and_then(flow_timestamp),
                },
            )
        })
        .collect()
}

fn flow_timestamp(timestamp: &FlowTimestamp) -> Option<DateTime<Utc>> {
    let value = serde_json::to_value(timestamp).ok()?;
    let text: String = serde_json::from_value(value).ok()?;
    Some(
        DateTime::parse_from_rfc3339(&text)
            .ok()?
            .with_timezone(&Utc),
    )
}

fn eligible(view: &TicketReadView) -> bool {
    matches!(
        view.ticket.state,
        TicketState::Closed {
            reason: CloseReason::Completed | CloseReason::Published
        }
    )
}

/// Identify all entries in the eligible population for gate reads.
pub(super) fn candidate_stages(views: &[TicketReadView]) -> Vec<(String, u32)> {
    views
        .iter()
        .filter(|view| eligible(view))
        .flat_map(|view| {
            view.ticket
                .entries
                .iter()
                .map(|entry| (view.ticket.id.0.clone(), entry.stage_number))
        })
        .collect()
}

/// Assemble date-filtered rows and retain a count of unknown finish dates.
pub(super) fn build_report(
    views: &[TicketReadView],
    timings: &HashMap<FlowExecutionId, FlowTiming>,
    gates: &HashMap<(String, u32), GateRead>,
    range: ReportRange,
) -> VelocityReport {
    let mut report = VelocityReport {
        rows: Vec::new(),
        excluded_missing_finish: 0,
        max_elapsed_ms: 0,
    };
    for view in views.iter().filter(|view| eligible(view)) {
        let finish = view
            .ticket
            .entries
            .last()
            .and_then(|entry| entry.execution_id.as_ref())
            .and_then(|id| timings.get(id))
            .and_then(|timing| timing.completed_at);
        let Some(finished_at) = finish else {
            report.excluded_missing_finish += 1;
            continue;
        };
        if !(range.from_ms..=range.to_ms).contains(&finished_at.timestamp_millis()) {
            continue;
        }
        let row = build_row(view, timings, gates, finished_at);
        if let Some(elapsed) = row.elapsed_ms {
            report.max_elapsed_ms = report.max_elapsed_ms.max(elapsed);
        }
        for segment in &row.segments {
            if let Some(end) = segment
                .start_offset_ms
                .zip(segment.duration_ms)
                .and_then(|(start, duration)| start.checked_add(duration))
            {
                report.max_elapsed_ms = report.max_elapsed_ms.max(end);
            }
        }
        report.rows.push(row);
    }
    report.rows.sort_by_key(|row| row.finished_at);
    report
}

/// One measured interval, kept separately from display offsets for overlap checks.
struct Interval {
    kind: SegmentKind,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
}

fn gate_opening(read: Option<&GateRead>, execution: Option<FlowExecutionId>) -> Option<DateTime<Utc>> {
    let GateRead::Progress(Some(progress)) = read? else {
        return None;
    };
    if !progress
        .execution_id()
        .is_some_and(|id| Some(id) == execution)
    {
        return None;
    }
    let opening = progress.opening.as_ref()?;
    if opening.basis == OpeningBasis::Historical || opening.opened_at == 0 {
        return None;
    }
    DateTime::from_timestamp(opening.opened_at, 0)
}

fn build_row(
    view: &TicketReadView,
    timings: &HashMap<FlowExecutionId, FlowTiming>,
    gates: &HashMap<(String, u32), GateRead>,
    finished_at: DateTime<Utc>,
) -> VelocityRow {
    let ticket = &view.ticket;
    let published = matches!(
        ticket.state,
        TicketState::Closed {
            reason: CloseReason::Published
        }
    );
    let origin = ticket
        .entries
        .first()
        .and_then(|entry| entry.execution_id.as_ref())
        .and_then(|id| timings.get(id))
        .and_then(|timing| timing.started_at);
    let end = if published {
        Some(finished_at)
    } else {
        ticket
            .entries
            .last()
            .and_then(|entry| {
                gate_opening(
                    gates.get(&(ticket.id.0.clone(), entry.stage_number)),
                    entry.execution_id,
                )
            })
            .map(|opening| opening.max(finished_at))
    };
    let elapsed_ms = origin
        .zip(end)
        .and_then(|(start, end)| (end >= start).then(|| (end - start).num_milliseconds()));
    let mut row = VelocityRow {
        title: ticket.title.clone(),
        finished_at,
        origin,
        elapsed_ms,
        segments: Vec::new(),
        flows_ms: None,
        gates_ms: None,
        partial: elapsed_ms.is_none(),
        overlap: false,
    };
    let mut intervals = Vec::new();
    let mut ambiguous_flow = false;
    for entry in &ticket.entries {
        let timing = entry.execution_id.as_ref().and_then(|id| timings.get(id));
        let start = timing.and_then(|timing| timing.started_at);
        let finish = timing.and_then(|timing| timing.completed_at);
        let name = entry.definition.step_name(entry.stage_number);
        if start
            .zip(finish)
            .is_some_and(|(start, finish)| finish < start)
        {
            ambiguous_flow = true;
        }
        add_segment(&mut row, &mut intervals, &name, SegmentKind::Flow, start, finish);
        if matches!(entry.definition, SequenceDefinition::Stage { .. }) {
            let opening = gate_opening(
                gates.get(&(ticket.id.0.clone(), entry.stage_number)),
                entry.execution_id,
            );
            let gate_end = finish
                .zip(opening)
                .map(|(finish, opening)| opening.max(finish));
            add_segment(&mut row, &mut intervals, &name, SegmentKind::GateWait, finish, gate_end);
        }
    }
    apply_totals(&mut row, &intervals, ambiguous_flow);
    row
}

fn add_segment(
    row: &mut VelocityRow,
    intervals: &mut Vec<Interval>,
    name: &str,
    kind: SegmentKind,
    start: Option<DateTime<Utc>>,
    end: Option<DateTime<Utc>>,
) {
    let measured = start.zip(end).filter(|(start, end)| end >= start);
    let start_offset_ms = row
        .origin
        .zip(start)
        .map(|(origin, start)| (start - origin).num_milliseconds());
    let duration_ms = measured.map(|(start, end)| (end - start).num_milliseconds());
    if let Some((start, end)) = measured {
        intervals.push(Interval { kind, start, end });
    } else {
        row.partial = true;
    }
    row.segments.push(Segment {
        name: name.to_owned(),
        kind: if measured.is_some() {
            kind
        } else {
            SegmentKind::Unavailable
        },
        start_offset_ms,
        duration_ms,
    });
}

/// Mark only categories participating in overlapping recorded intervals.
fn apply_totals(row: &mut VelocityRow, intervals: &[Interval], ambiguous_flow: bool) {
    let mut flow_overlap = ambiguous_flow;
    let mut gate_overlap = false;
    for (index, left) in intervals.iter().enumerate() {
        for right in &intervals[index + 1..] {
            if left.start < right.end && right.start < left.end {
                flow_overlap |= left.kind == SegmentKind::Flow || right.kind == SegmentKind::Flow;
                gate_overlap |= left.kind == SegmentKind::GateWait || right.kind == SegmentKind::GateWait;
            }
        }
    }
    row.overlap = flow_overlap || gate_overlap;
    row.partial |= row.overlap;
    if !flow_overlap {
        row.flows_ms = sum_kind(intervals, SegmentKind::Flow);
    }
    if !gate_overlap {
        row.gates_ms = sum_kind(intervals, SegmentKind::GateWait);
    }
    if intervals.iter().any(|interval| match interval.kind {
        SegmentKind::Flow => row.flows_ms.is_none(),
        SegmentKind::GateWait => row.gates_ms.is_none(),
        SegmentKind::Unavailable => false,
    }) {
        row.partial = true;
    }
}

fn sum_kind(intervals: &[Interval], kind: SegmentKind) -> Option<i64> {
    let mut sum: Option<i64> = None;
    for interval in intervals.iter().filter(|interval| interval.kind == kind) {
        let duration = (interval.end - interval.start).num_milliseconds();
        sum = Some(match sum {
            Some(value) => value.checked_add(duration)?,
            None => duration,
        });
    }
    sum
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use aves::flow::{FlowExecutionId, FlowId};
    use chrono::{DateTime, Utc};
    use serde_json::{Value, json};
    use uuid::Uuid;

    use super::{FlowTiming, GateRead, ReportRange, SegmentKind, VelocityReport, build_report};
    use hades::gate::{GateEvaluation, GateOpening, GatePolicySelection, GateProgress, OpeningBasis, StageRunBasis};
    use hades::ticket::TicketReadView;

    fn execution(id: u128) -> FlowExecutionId {
        FlowExecutionId(Uuid::from_u128(id))
    }

    fn view(published: bool, ids: &[u128]) -> TicketReadView {
        let entries: Vec<Value> = ids
            .iter()
            .enumerate()
            .map(|(index, id)| {
                let child = json!({"interactive":{"config":{"provider":"test"}}});
                let definition = if published && index + 1 == ids.len() {
                    json!({"publication":{"child":child,"name":"publish"}})
                } else {
                    json!({"stage":{"stage":{"name":"flow","child":child,"gate":"userOpen","permissionSetIds":[]}}})
                };
                json!({"stageNumber":index as u32, "definition":definition, "status":"upcoming",
                "childFlowId":null, "executionId":execution(*id), "sessionId":null})
            })
            .collect();
        let reason = if published { "published" } else { "completed" };
        serde_json::from_value(json!({
            "ticket":{"id":"ticket","projectId":"project","title":"Ticket",
                "state":{"closed":{"reason":reason}},"currentStage":0,"entries":entries},
            "projectName":"Project","gates":[],"currentFact":{"kind":"closed","text":"closed"},
            "record":{"level":"full","reason":null,"shape":null,"files":[],"commits":[],"scripts":null}
        }))
        .unwrap()
    }

    fn timing(start_ms: Option<i64>, finish_ms: Option<i64>) -> FlowTiming {
        FlowTiming {
            started_at: start_ms.map(|ms| DateTime::<Utc>::from_timestamp_millis(ms).unwrap()),
            completed_at: finish_ms.map(|ms| DateTime::<Utc>::from_timestamp_millis(ms).unwrap()),
        }
    }

    fn gate(id: u128, seconds: i64, basis: OpeningBasis) -> GateRead {
        let opening: GateOpening = serde_json::from_value(json!({
            "ticketId":"ticket","stageNumber":0,"basis":basis,"openedAt":seconds,
            "executionId":execution(id),"evidence":{"userOpen":{"decisionId":"decision"}}
        }))
        .unwrap();
        GateRead::Progress(Some(Box::new(GateProgress {
            selection: GatePolicySelection::UserOpen,
            run: StageRunBasis::Execution {
                flow_id: FlowId(Uuid::from_u128(id)),
                execution_id: execution(id),
            },
            evaluation: GateEvaluation::Open,
            rules: vec![],
            votes: vec![],
            opening: Some(opening),
        })))
    }

    fn report(
        view: TicketReadView,
        timings: HashMap<FlowExecutionId, FlowTiming>,
        gates: HashMap<(String, u32), GateRead>,
    ) -> VelocityReport {
        build_report(
            &[view],
            &timings,
            &gates,
            ReportRange {
                from_ms: 0,
                to_ms: 100_000_000,
            },
        )
    }

    fn gate_key(stage: u32) -> (String, u32) {
        ("ticket".to_owned(), stage)
    }

    #[test]
    fn mismatched_execution_makes_gate_wait_unavailable() {
        let view = view(false, &[1]);
        let timings = HashMap::from([(execution(1), timing(Some(1_000), Some(2_000)))]);
        let gates = HashMap::from([(gate_key(0), gate(2, 3, OpeningBasis::UserOpen))]);
        let result = report(view, timings, gates);
        assert_eq!(result.rows[0].segments[1].kind, SegmentKind::Unavailable);
        assert_eq!(result.rows[0].elapsed_ms, None);
    }

    #[test]
    fn historical_opening_has_no_gate_wait_or_elapsed_end() {
        let view = view(false, &[1]);
        let timings = HashMap::from([(execution(1), timing(Some(1_000), Some(2_000)))]);
        let gates = HashMap::from([(gate_key(0), gate(1, 3, OpeningBasis::Historical))]);
        let result = report(view, timings, gates);
        assert_eq!(result.rows[0].segments[1].duration_ms, None);
        assert_eq!(result.rows[0].elapsed_ms, None);
        assert!(result.rows[0].partial);
    }

    #[test]
    fn zero_opening_has_no_gate_wait_or_elapsed_end() {
        let view = view(false, &[1]);
        let timings = HashMap::from([(execution(1), timing(Some(1_000), Some(2_000)))]);
        let gates = HashMap::from([(gate_key(0), gate(1, 0, OpeningBasis::UserOpen))]);
        let result = report(view, timings, gates);
        assert_eq!(result.rows[0].segments[1].duration_ms, None);
        assert_eq!(result.rows[0].elapsed_ms, None);
        assert!(result.rows[0].partial);
    }

    #[test]
    fn early_opening_clamps_gate_wait_to_zero() {
        let view = view(false, &[1]);
        let timings = HashMap::from([(execution(1), timing(Some(1_000), Some(3_000)))]);
        let gates = HashMap::from([(gate_key(0), gate(1, 2, OpeningBasis::UserOpen))]);
        let result = report(view, timings, gates);
        assert_eq!(result.rows[0].segments[1].duration_ms, Some(0));
        assert_eq!(result.rows[0].elapsed_ms, Some(2_000));
    }

    #[test]
    fn completed_elapsed_includes_later_gate_opening() {
        let view = view(false, &[1]);
        let timings = HashMap::from([(execution(1), timing(Some(1_000), Some(3_000)))]);
        let gates = HashMap::from([(gate_key(0), gate(1, 5, OpeningBasis::UserOpen))]);
        let result = report(view, timings, gates);
        assert_eq!(result.rows[0].elapsed_ms, Some(4_000));
    }

    #[test]
    fn published_elapsed_ends_at_publication_finish() {
        let view = view(true, &[1, 2]);
        let timings = HashMap::from([
            (execution(1), timing(Some(1_000), Some(2_000))),
            (execution(2), timing(Some(3_000), Some(5_000))),
        ]);
        let gates = HashMap::from([(gate_key(0), gate(1, 2, OpeningBasis::UserOpen))]);
        let result = report(view, timings, gates);
        assert_eq!(result.rows[0].elapsed_ms, Some(4_000));
        assert_eq!(result.rows[0].segments.len(), 3);
    }

    #[test]
    fn missing_first_start_does_not_use_later_start_as_origin() {
        let view = view(true, &[1, 2]);
        let timings = HashMap::from([
            (execution(1), timing(None, Some(2_000))),
            (execution(2), timing(Some(3_000), Some(5_000))),
        ]);
        let result = report(view, timings, HashMap::new());
        assert_eq!(result.rows[0].origin, None);
        assert_eq!(result.rows[0].elapsed_ms, None);
        assert!(result.rows[0].partial);
    }

    #[test]
    fn origin_uses_first_entry_not_earliest_start() {
        let view = view(true, &[1, 2]);
        let timings = HashMap::from([
            (execution(1), timing(Some(3_000), Some(4_000))),
            (execution(2), timing(Some(1_000), Some(5_000))),
        ]);
        let result = report(view, timings, HashMap::new());
        assert_eq!(result.rows[0].origin.unwrap().timestamp_millis(), 3_000);
        assert_eq!(result.rows[0].elapsed_ms, Some(2_000));
    }

    #[test]
    fn missing_finish_is_excluded_and_counted() {
        let view = view(false, &[1]);
        let timings = HashMap::from([(execution(1), timing(Some(1_000), None))]);
        let result = report(view, timings, HashMap::new());
        assert!(result.rows.is_empty());
        assert_eq!(result.excluded_missing_finish, 1);
    }

    #[test]
    fn period_includes_both_boundaries_and_excludes_outside() {
        let views = vec![view(true, &[1]), view(true, &[2]), view(true, &[3]), view(true, &[4])];
        let timings = HashMap::from([
            (execution(1), timing(Some(0), Some(999))),
            (execution(2), timing(Some(0), Some(1_000))),
            (execution(3), timing(Some(0), Some(2_000))),
            (execution(4), timing(Some(0), Some(2_001))),
        ]);
        let result = build_report(
            &views,
            &timings,
            &HashMap::new(),
            ReportRange {
                from_ms: 1_000,
                to_ms: 2_000,
            },
        );
        assert_eq!(result.rows.len(), 2);
        assert_eq!(result.rows[0].finished_at.timestamp_millis(), 1_000);
        assert_eq!(result.rows[1].finished_at.timestamp_millis(), 2_000);
        assert_eq!(result.excluded_missing_finish, 0);
    }

    #[test]
    fn overlapping_flows_make_flow_total_unavailable() {
        let view = view(true, &[1, 2]);
        let timings = HashMap::from([
            (execution(1), timing(Some(1_000), Some(4_000))),
            (execution(2), timing(Some(3_000), Some(5_000))),
        ]);
        let gates = HashMap::from([(gate_key(0), gate(1, 4, OpeningBasis::UserOpen))]);
        let result = report(view, timings, gates);
        assert!(result.rows[0].overlap);
        assert_eq!(result.rows[0].flows_ms, None);
    }

    #[test]
    fn failed_gate_read_only_invalidates_that_gate_wait() {
        let view = view(false, &[1, 2]);
        let timings = HashMap::from([
            (execution(1), timing(Some(1_000), Some(2_000))),
            (execution(2), timing(Some(4_000), Some(5_000))),
        ]);
        let gates = HashMap::from([
            (gate_key(0), GateRead::Failed),
            (gate_key(1), gate(2, 6, OpeningBasis::UserOpen)),
        ]);
        let result = report(view, timings, gates);
        let row = &result.rows[0];
        assert_eq!(row.segments[1].kind, SegmentKind::Unavailable);
        assert_eq!(row.segments[3].duration_ms, Some(1_000));
        assert_eq!(row.flows_ms, Some(2_000));
        assert_eq!(row.elapsed_ms, Some(5_000));
    }

    #[test]
    fn partial_ten_hour_flow_extends_shared_axis() {
        let view = view(false, &[1]);
        let timings = HashMap::from([(execution(1), timing(Some(1_000), Some(36_001_000)))]);
        let gates = HashMap::from([(gate_key(0), gate(1, 0, OpeningBasis::Historical))]);
        let result = report(view, timings, gates);
        assert_eq!(result.rows[0].elapsed_ms, None);
        assert_eq!(result.rows[0].segments[0].duration_ms, Some(36_000_000));
        assert_eq!(result.max_elapsed_ms, 36_000_000);
    }

    #[test]
    fn measured_segment_end_can_exceed_known_elapsed() {
        let view = view(true, &[1, 2]);
        let timings = HashMap::from([
            (execution(1), timing(Some(1_000), Some(10_000))),
            (execution(2), timing(Some(2_000), Some(5_000))),
        ]);
        let result = report(view, timings, HashMap::new());
        assert_eq!(result.rows[0].elapsed_ms, Some(4_000));
        assert_eq!(result.max_elapsed_ms, 9_000);
    }
}
