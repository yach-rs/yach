//! Read-only report queries over Corv's published operations.

use aves::OperationDispatchFuture;
use aves::bus::BusRpcContext;
use chrono::NaiveDate;
use corv::{DiscussAllowanceProjection, DiscussError, discuss_operation_descriptors_with_root_error};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use hades::utils::error::YachError;

/// Inclusive UTC millisecond boundaries for a report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ReportRange {
    pub(super) from_ms: i64,
    pub(super) to_ms: i64,
}

impl ReportRange {
    /// Resolve whole UTC days ending today.
    pub(super) fn preset_days(days: i64, today: NaiveDate) -> ReportRange {
        let midnight = today
            .and_time(chrono::NaiveTime::MIN)
            .and_utc()
            .timestamp_millis();
        let from = i128::from(midnight) - (i128::from(days) - 1) * 86_400_000;
        ReportRange {
            from_ms: from.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64,
            to_ms: midnight + 86_399_999,
        }
    }

    /// Resolve an inclusive range without rejecting reversed dates.
    pub(super) fn custom(from: NaiveDate, to: NaiveDate) -> ReportRange {
        ReportRange {
            from_ms: from
                .and_time(chrono::NaiveTime::MIN)
                .and_utc()
                .timestamp_millis(),
            to_ms: to
                .and_time(chrono::NaiveTime::MIN)
                .and_utc()
                .timestamp_millis()
                + 86_399_999,
        }
    }

    pub(super) fn is_ordered(&self) -> bool {
        self.from_ms <= self.to_ms
    }
}

/// Usage dimensions presented by Reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum UsageGroupBy {
    Provider,
    Model,
    Session,
    UtcDay,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AllowanceHistoryInput {
    from_ms: i64,
    to_ms: i64,
    provider_name: Option<String>,
    group_by: AllowanceGroupBy,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum AllowanceGroupBy {
    Provider,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TokenUsageInput {
    from_ms: i64,
    to_ms: i64,
    provider_name: Option<String>,
    model_id: Option<String>,
    group_by: UsageGroupBy,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CurrentAllowanceReply {
    pub(super) entries: Vec<DiscussAllowanceProjection>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AllowanceHistoryReply {
    pub(super) report: AllowanceHistoryReport,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AllowanceHistoryReport {
    pub(super) rows: Vec<AllowanceHistoryRow>,
    pub(super) truncated: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AllowanceHistoryRow {
    pub(super) observations: Vec<AllowanceSample>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AllowanceSample {
    pub(super) provider: String,
    pub(super) observed_at_ms: i64,
    pub(super) projection: DiscussAllowanceProjection,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TokenUsageReply {
    pub(super) report: TokenUsageReport,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TokenUsageReport {
    pub(super) rows: Vec<UsageRow>,
    pub(super) truncated: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct UsageRow {
    pub(super) key: UsageKey,
    pub(super) tokens: UsageTokens,
    pub(super) coverage: UsageCoverage,
    pub(super) calculated_cost_usd: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct UsageKey {
    pub(super) provider: Option<String>,
    pub(super) model_id: Option<String>,
    pub(super) session_id: Option<String>,
    pub(super) bucket_start_ms: Option<i64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct UsageTokens {
    pub(super) input_tokens: Option<u64>,
    pub(super) output_tokens: Option<u64>,
    pub(super) thought_tokens: Option<u64>,
    pub(super) cached_read_tokens: Option<u64>,
    pub(super) cached_write_tokens: Option<u64>,
    pub(super) total_tokens: Option<u64>,
    pub(super) throughput_output_tokens: u64,
    pub(super) throughput_end_to_end_ms: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct UsageCoverage {
    pub(super) turns_total: u64,
    pub(super) turns_with_calculated_cost: u64,
}

fn dispatch(
    requests: BusRpcContext,
    operation: &str,
    input: Value,
) -> Result<OperationDispatchFuture<YachError>, YachError> {
    let descriptor = discuss_operation_descriptors_with_root_error::<YachError>()
        .into_iter()
        .find(|descriptor| descriptor.qualified_operation == operation)
        .ok_or_else(|| DiscussError::UnsupportedCapability {
            capability: operation.to_owned(),
        })?;
    Ok((descriptor.dispatch)(requests, input))
}

/// Read the shared current allowance snapshot.
pub(super) async fn read_current_allowance(requests: BusRpcContext) -> Result<CurrentAllowanceReply, YachError> {
    let input = serde_json::to_value(serde_json::Map::<String, Value>::new()).map_err(DiscussError::from)?;
    let output = dispatch(requests.clone(), "discuss.getCurrentAllowance", input)?.await?;
    Ok(serde_json::from_value(output).map_err(DiscussError::from)?)
}

/// Read historical allowance grouped by provider.
pub(super) async fn read_allowance_history(
    requests: BusRpcContext,
    range: ReportRange,
) -> Result<AllowanceHistoryReply, YachError> {
    let input = serde_json::to_value(AllowanceHistoryInput {
        from_ms: range.from_ms,
        to_ms: range.to_ms,
        provider_name: None,
        group_by: AllowanceGroupBy::Provider,
    })
    .map_err(DiscussError::from)?;
    let output = dispatch(requests.clone(), "discuss.getAllowanceReport", input)?.await?;
    Ok(serde_json::from_value(output).map_err(DiscussError::from)?)
}

/// Read token usage for the selected grouping.
pub(super) async fn read_token_usage(
    requests: BusRpcContext,
    range: ReportRange,
    group_by: UsageGroupBy,
) -> Result<TokenUsageReply, YachError> {
    read_filtered_token_usage(requests, range, group_by, None, None).await
}

pub(super) async fn read_filtered_token_usage(
    requests: BusRpcContext,
    range: ReportRange,
    group_by: UsageGroupBy,
    provider_name: Option<String>,
    model_id: Option<String>,
) -> Result<TokenUsageReply, YachError> {
    let input = serde_json::to_value(TokenUsageInput {
        from_ms: range.from_ms,
        to_ms: range.to_ms,
        provider_name,
        model_id,
        group_by,
    })
    .map_err(DiscussError::from)?;
    let output = dispatch(requests.clone(), "discuss.getTokenUsageReport", input)?.await?;
    Ok(serde_json::from_value(output).map_err(DiscussError::from)?)
}
