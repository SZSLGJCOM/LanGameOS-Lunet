//! Common text format for Vulkan submit/readback results. Each driver defines its
//! own source type so an Android measurement cannot qualify a guest-only driver.

use crate::backend::{SmokeTest, VulkanCaps};
use crate::manifest::Sha256Digest;
use std::fmt::Write;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectReport<S> {
    pub source: Option<S>,
    pub icd_sha256: Option<String>,
    pub caps: VulkanCaps,
    pub smoke: SmokeTest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectDecision {
    pub caps: Option<VulkanCaps>,
    pub smoke: Option<SmokeTest>,
    /// Diagnostic text for the GPU probe details.
    pub trace: String,
}

impl CollectDecision {
    pub fn has_outcome(&self) -> bool {
        matches!(self.smoke, Some(SmokeTest::Passed | SmokeTest::Failed))
    }

    fn not_run(reason: &str) -> Self {
        Self {
            caps: None,
            smoke: None,
            trace: format!("collect=not_run reason={reason}"),
        }
    }
}

fn smoke_label(smoke: SmokeTest) -> &'static str {
    match smoke {
        SmokeTest::Passed => "passed",
        SmokeTest::Failed => "failed",
        SmokeTest::NotRun => "not_run",
    }
}

impl<S: Copy> CollectReport<S> {
    pub(crate) fn parse(text: &str, parse_source: fn(&str) -> Option<S>) -> Self {
        let mut report = Self {
            source: None,
            icd_sha256: None,
            caps: VulkanCaps::default(),
            smoke: SmokeTest::NotRun,
        };
        for raw in text.lines() {
            let line = raw.split('#').next().unwrap_or_default().trim();
            let Some((key, value)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            let value = value.trim();
            match key {
                "source" => report.source = parse_source(&value.to_ascii_lowercase()),
                "icd_sha256" => report.icd_sha256 = Some(value.to_ascii_lowercase()),
                "smoke" => {
                    report.smoke = match value {
                        "passed" => SmokeTest::Passed,
                        "failed" => SmokeTest::Failed,
                        _ => SmokeTest::NotRun,
                    };
                }
                "api" => {
                    if let Some((major, minor)) = value.split_once('.')
                        && let (Ok(major), Ok(minor)) = (major.parse(), minor.parse())
                    {
                        report.caps.api_major = major;
                        report.caps.api_minor = minor;
                    }
                }
                "push" => {
                    if let Ok(n) = value.parse() {
                        report.caps.max_push_constants_size = n;
                    }
                }
                "ext" => report.caps.extensions.push(value.to_owned()),
                "feature" => report.caps.supported_features.push(value.to_owned()),
                _ => {}
            }
        }
        report
    }

    pub(crate) fn format(&self, source_name: fn(S) -> &'static str) -> String {
        let source = self.source.map(source_name).unwrap_or("rejected");
        let smoke = smoke_label(self.smoke);
        let mut text = format!("source {source}\nsmoke {smoke}\n");
        if let Some(sha) = &self.icd_sha256 {
            writeln!(text, "icd_sha256 {sha}").unwrap();
        }
        let caps = &self.caps;
        if caps.api_major != 0 || caps.api_minor != 0 {
            writeln!(text, "api {}.{}", caps.api_major, caps.api_minor).unwrap();
        }
        if caps.max_push_constants_size != 0 {
            writeln!(text, "push {}", caps.max_push_constants_size).unwrap();
        }
        for ext in &caps.extensions {
            writeln!(text, "ext {ext}").unwrap();
        }
        for feature in &caps.supported_features {
            writeln!(text, "feature {feature}").unwrap();
        }
        text
    }
}

/// Match the measured driver before accepting either a success or a failure.
pub(crate) fn apply<S: Copy>(
    expected: Option<&str>,
    report: Option<&CollectReport<S>>,
    trace_source: fn(S) -> &'static str,
    measured_caps: fn(&VulkanCaps) -> Option<VulkanCaps>,
) -> CollectDecision {
    let Some(report) = report else {
        return CollectDecision::not_run("no_live_report");
    };
    let Some(source) = report.source else {
        return CollectDecision::not_run("rejected_source");
    };
    let Some((expected, sha)) = expected.zip(report.icd_sha256.as_deref()) else {
        return CollectDecision::not_run("icd_mismatch");
    };
    if Sha256Digest::from_hex(expected).is_err() || !expected.eq_ignore_ascii_case(sha) {
        return CollectDecision::not_run("icd_mismatch");
    }
    let source = trace_source(source);
    let smoke = smoke_label(report.smoke);
    CollectDecision {
        caps: measured_caps(&report.caps),
        smoke: Some(report.smoke),
        trace: format!("collect={source} smoke={smoke} sha={sha}"),
    }
}
