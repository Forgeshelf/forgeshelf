//! Prometheus metrics, in the text exposition format: request counters
//! kept here, the rest read on each scrape (cache counters, tasks,
//! database counts).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Mutex;
use std::time::Instant;

use actix_web::Error;
use actix_web::body::MessageBody;
use actix_web::dev::{ServiceRequest, ServiceResponse};
use actix_web::middleware::Next;
use actix_web::web;

/// Route pattern, method, status.
type RequestKey = (String, String, u16);
/// Requests, seconds spent.
type RequestStats = (u64, f64);

/// Request counters, by route pattern, method and status.
#[derive(Default)]
pub struct HttpMetrics {
    requests: Mutex<BTreeMap<RequestKey, RequestStats>>,
}

impl HttpMetrics {
    pub fn record(&self, route: &str, method: &str, status: u16, seconds: f64) {
        let mut map = self.requests.lock().expect("metrics lock");
        let entry = map
            .entry((route.to_owned(), method.to_owned(), status))
            .or_default();
        entry.0 += 1;
        entry.1 += seconds;
    }

    /// `forgeshelf_http_requests_total` and the duration sum, by label.
    pub fn render(&self, out: &mut String) {
        let map = self.requests.lock().expect("metrics lock");
        help(
            out,
            "forgeshelf_http_requests_total",
            "counter",
            "HTTP requests handled.",
        );
        for ((route, method, status), (count, _)) in map.iter() {
            let _ = writeln!(
                out,
                "forgeshelf_http_requests_total{{route=\"{}\",method=\"{method}\",status=\"{status}\"}} {count}",
                escape(route)
            );
        }
        help(
            out,
            "forgeshelf_http_request_duration_seconds_total",
            "counter",
            "Time spent handling HTTP requests.",
        );
        for ((route, method, status), (_, seconds)) in map.iter() {
            let _ = writeln!(
                out,
                "forgeshelf_http_request_duration_seconds_total{{route=\"{}\",method=\"{method}\",status=\"{status}\"}} {seconds}",
                escape(route)
            );
        }
    }
}

/// Middleware: counts each request under its route pattern (never the
/// raw path, which would make one series per package file).
/// The standard methods by name, any other as `OTHER`: clients choose
/// the method, and each label value is a series kept forever.
fn method_label(method: &str) -> &'static str {
    match method {
        "GET" => "GET",
        "HEAD" => "HEAD",
        "POST" => "POST",
        "PUT" => "PUT",
        "PATCH" => "PATCH",
        "DELETE" => "DELETE",
        "OPTIONS" => "OPTIONS",
        _ => "OTHER",
    }
}

pub async fn track(
    req: ServiceRequest,
    next: Next<impl MessageBody>,
) -> Result<ServiceResponse<impl MessageBody>, Error> {
    let metrics = req.app_data::<web::Data<HttpMetrics>>().cloned();
    let route = req
        .match_pattern()
        .unwrap_or_else(|| "unmatched".to_owned());
    let method = method_label(req.method().as_str()).to_owned();
    let start = Instant::now();
    let res = next.call(req).await?;
    if let Some(metrics) = metrics {
        metrics.record(
            &route,
            &method,
            res.status().as_u16(),
            start.elapsed().as_secs_f64(),
        );
    }
    Ok(res)
}

/// `# HELP` and `# TYPE` lines.
pub fn help(out: &mut String, name: &str, kind: &str, text: &str) {
    let _ = writeln!(out, "# HELP {name} {text}");
    let _ = writeln!(out, "# TYPE {name} {kind}");
}

/// One sample without labels.
pub fn sample(out: &mut String, name: &str, kind: &str, text: &str, value: impl std::fmt::Display) {
    help(out, name, kind, text);
    let _ = writeln!(out, "{name} {value}");
}

/// A label value, escaped as the exposition format wants.
pub fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_methods_share_one_label() {
        assert_eq!(method_label("GET"), "GET");
        assert_eq!(method_label("FOO1"), "OTHER");
        assert_eq!(method_label("get"), "OTHER");
    }

    #[test]
    fn requests_are_counted_by_route_method_and_status() {
        let m = HttpMetrics::default();
        m.record("/apt/{tail:.*}", "GET", 200, 0.5);
        m.record("/apt/{tail:.*}", "GET", 200, 0.25);
        m.record("/api/v1/sources", "POST", 201, 0.1);
        let mut out = String::new();
        m.render(&mut out);
        assert!(out.contains(
            "forgeshelf_http_requests_total{route=\"/apt/{tail:.*}\",method=\"GET\",status=\"200\"} 2"
        ));
        assert!(out.contains(
            "forgeshelf_http_request_duration_seconds_total{route=\"/apt/{tail:.*}\",method=\"GET\",status=\"200\"} 0.75"
        ));
        assert!(out.contains("# TYPE forgeshelf_http_requests_total counter"));
    }

    #[test]
    fn label_values_are_escaped() {
        assert_eq!(escape("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
    }
}
