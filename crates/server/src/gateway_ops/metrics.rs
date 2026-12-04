//! Bounded metrics read with labels discarded before serialization.
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::Duration;

use futures_util::StreamExt;
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GatewayMetrics {
    state: &'static str,
    samples: BTreeMap<String, f64>,
}
fn parse(text: &str) -> BTreeMap<String, f64> {
    let mut samples = BTreeMap::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let Some((label, value)) = line.rsplit_once(' ') else {
            continue;
        };
        let name = label.split('{').next().unwrap_or_default();
        // Histogram buckets and summary quantiles cannot be summed across labels.
        if !(name.ends_with("_total") || name.ends_with("_count") || name.ends_with("_sum"))
            || name.len() > 100
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            continue;
        }
        let Ok(value) = value.parse::<f64>() else {
            continue;
        };
        if !value.is_finite() || (samples.len() >= 128 && !samples.contains_key(name)) {
            continue;
        }
        let sum = samples.entry(name.to_owned()).or_insert(0.0);
        if (*sum + value).is_finite() {
            *sum += value;
        }
    }
    samples
}
pub(crate) async fn metrics(address: Option<SocketAddr>) -> GatewayMetrics {
    let mut result = GatewayMetrics {
        state: "disabled",
        samples: BTreeMap::new(),
    };
    let Some(address) = address else {
        return result;
    };
    result.state = "unavailable";
    let read = async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(2))
            .build()
            .ok()?;
        let response = client
            .get(format!("http://{address}/metrics"))
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let mut stream = response.bytes_stream();
        let mut body = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.ok()?;
            if body.len() + chunk.len() > 512 * 1024 {
                return None;
            }
            body.extend_from_slice(&chunk);
        }
        Some(parse(std::str::from_utf8(&body).ok()?))
    };
    if let Ok(Some(samples)) = tokio::time::timeout(Duration::from_secs(3), read).await {
        result.state = "available";
        result.samples = samples;
    }
    result
}
#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]
    use super::*;
    #[test]
    fn aggregates_without_labels_payloads_or_nonfinite_values() {
        let samples = parse(
            "calls_total{key=\"private\"} 2\ncalls_total{key=\"other\"} 3\nlatency_bucket{le=\"1\"} 9\nbad_total NaN\nraw_secret 99\n",
        );
        assert_eq!(samples.len(), 1);
        assert_eq!(samples["calls_total"], 5.0);
        assert!(
            !serde_json::to_string(&samples)
                .expect("serialize metrics")
                .contains("private")
        );
    }
}
