//! Read-only report queries over Corv's published operations.

use chrono::NaiveDate;
use corv::DiscussAllowanceProjection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

/// Construct the wire input used by token usage polling.
pub(super) fn token_usage_input(
    group_by: UsageGroupBy,
    range: ReportRange,
    provider: Option<&str>,
    model: Option<&str>,
) -> Value {
    serde_json::to_value(TokenUsageInput {
        from_ms: range.from_ms,
        to_ms: range.to_ms,
        provider_name: provider.map(str::to_owned),
        model_id: model.map(str::to_owned),
        group_by,
    })
    .expect("token usage input is serializable")
}

/// Construct the wire input used by allowance history polling.
pub(super) fn allowance_history_input(range: ReportRange) -> Value {
    serde_json::to_value(AllowanceHistoryInput {
        from_ms: range.from_ms,
        to_ms: range.to_ms,
        provider_name: None,
        group_by: AllowanceGroupBy::Provider,
    })
    .expect("allowance history input is serializable")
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
}

#[cfg(test)]
mod input_tests {
    use super::{ReportRange, UsageGroupBy, allowance_history_input, token_usage_input};
    use serde_json::json;

    #[test]
    fn builders_preserve_the_wire_input_shape() {
        let range = ReportRange { from_ms: 1, to_ms: 2 };
        assert_eq!(
            token_usage_input(UsageGroupBy::UtcDay, range, Some("p"), None),
            json!({
                "fromMs": 1, "toMs": 2, "providerName": "p", "modelId": null, "groupBy": "utc_day"
            })
        );
        assert_eq!(
            allowance_history_input(range),
            json!({
                "fromMs": 1, "toMs": 2, "providerName": null, "groupBy": "provider"
            })
        );
    }
}
