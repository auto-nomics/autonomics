//! DeepSeek prepaid balance (Orca `fetchDeepSeekUsage`): an API key against
//! `api.deepseek.com/user/balance`.

use serde_json::Value;

use super::{FetchContext, failed, send, text, unavailable};
use crate::usage::credentials::{self as creds, now_ms};
use crate::usage::types::{
    PrepaidBalance, PrepaidBalanceEntry, ProviderUsageSnapshot, UsageFailureKind, UsageProviderId,
    UsageStatus,
};

const BALANCE_URL: &str = "https://api.deepseek.com/user/balance";
const NOT_CONFIGURED: &str = "DeepSeek API key not configured";

/// `balance_infos` as balances, USD first, then CNY, then the rest.
/// `None` when the payload contradicts itself: a currency listed twice, or
/// an available balance without any currency.
pub(super) fn parse(body: &Value) -> Option<PrepaidBalance> {
    let available = body.get("is_available").and_then(Value::as_bool)?;
    let infos = body.get("balance_infos")?.as_array()?;
    let rank = |currency: &str| match currency {
        "USD" => 0,
        "CNY" => 1,
        _ => 2,
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut entries: Vec<PrepaidBalanceEntry> = Vec::new();
    for info in infos.iter().take(8) {
        let currency = text(info, "currency")?.to_ascii_uppercase();
        let (total, granted, topped_up) = (
            creds::number(info.get("total_balance")?)?,
            creds::number(info.get("granted_balance")?)?,
            creds::number(info.get("topped_up_balance")?)?,
        );
        if !seen.insert(currency.clone()) {
            return None;
        }
        entries.push(PrepaidBalanceEntry {
            currency_code: currency.clone(),
            total,
            granted,
            topped_up,
        });
    }
    if available && entries.is_empty() {
        return None;
    }
    entries.sort_by(|a, b| {
        rank(&a.currency_code)
            .cmp(&rank(&b.currency_code))
            .then_with(|| a.currency_code.cmp(&b.currency_code))
    });
    Some(PrepaidBalance { available, entries })
}

pub(super) async fn fetch(ctx: &FetchContext<'_>) -> ProviderUsageSnapshot {
    let now = now_ms();
    let Some(api_key) = ctx
        .secret("api_key")
        .map(str::to_string)
        .or_else(|| ctx.env.get("DEEPSEEK_API_KEY"))
    else {
        return unavailable(
            UsageProviderId::Deepseek,
            now,
            NOT_CONFIGURED,
            UsageFailureKind::MissingCredentials,
        );
    };
    let credential_source = if ctx.secret("api_key").is_some() {
        "api-key"
    } else {
        "env"
    };
    let with_source = |mut snapshot: ProviderUsageSnapshot| {
        snapshot.metadata.credential_source = Some(credential_source.to_string());
        snapshot
    };
    let reply = match send(
        ctx.client,
        ctx.client
            .get(BALANCE_URL)
            .header("Authorization", format!("Bearer {api_key}"))
            .header("Accept", "application/json"),
    )
    .await
    {
        Ok(reply) => reply,
        Err(failure) => {
            let message = if failure == super::HttpFailure::Network {
                "DeepSeek balance request failed"
            } else {
                "DeepSeek balance request timed out"
            };
            return with_source(failed(
                UsageProviderId::Deepseek,
                now,
                message,
                UsageFailureKind::Network,
            ));
        }
    };
    if !reply.ok() {
        let (message, kind) = match reply.status {
            401 | 403 => (
                "DeepSeek rejected the API key",
                UsageFailureKind::StaleToken,
            ),
            429 => (
                "DeepSeek balance request was rate-limited",
                UsageFailureKind::RateLimited,
            ),
            _ => (
                "DeepSeek balance service returned an error",
                UsageFailureKind::Server,
            ),
        };
        let mut snapshot = failed(UsageProviderId::Deepseek, now, message, kind);
        snapshot.metadata.retry_at_ms = reply.retry_at(now);
        return with_source(snapshot);
    }
    let Some(balance) = reply.body.as_ref().and_then(parse) else {
        return with_source(failed(
            UsageProviderId::Deepseek,
            now,
            "DeepSeek returned an invalid balance payload",
            UsageFailureKind::Parse,
        ));
    };
    let mut snapshot = ProviderUsageSnapshot::empty(UsageProviderId::Deepseek, now);
    snapshot.status = UsageStatus::Ok;
    snapshot.prepaid_balance = Some(balance);
    snapshot.metadata.source = Some("web".into());
    snapshot.metadata.last_successful_source = Some("web".into());
    with_source(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balances_sort_usd_then_cny_then_the_rest() {
        let body = serde_json::json!({"is_available": true, "balance_infos": [
            {"currency": "eur", "total_balance": "3.5", "granted_balance": "0", "topped_up_balance": "3.5"},
            {"currency": "CNY", "total_balance": "88.5", "granted_balance": "50", "topped_up_balance": "38.5"},
            {"currency": "usd", "total_balance": "12.40", "granted_balance": "2.40", "topped_up_balance": "10"}
        ]});
        let balance = parse(&body).unwrap();
        let currencies: Vec<&str> = balance
            .entries
            .iter()
            .map(|e| e.currency_code.as_str())
            .collect();
        assert_eq!(currencies, vec!["USD", "CNY", "EUR"]);
        assert_eq!(balance.entries[0].total, 12.40);
        assert!(balance.available);
    }

    #[test]
    fn contradictory_payloads_are_rejected() {
        assert!(parse(&serde_json::json!({"is_available": true, "balance_infos": []})).is_none());
        let duplicate = serde_json::json!({"is_available": false, "balance_infos": [
            {"currency": "USD", "total_balance": "1", "granted_balance": "0", "topped_up_balance": "1"},
            {"currency": "usd", "total_balance": "2", "granted_balance": "0", "topped_up_balance": "2"}
        ]});
        assert!(parse(&duplicate).is_none());
        let unavailable =
            parse(&serde_json::json!({"is_available": false, "balance_infos": []})).unwrap();
        assert!(!unavailable.available && unavailable.entries.is_empty());
    }
}
