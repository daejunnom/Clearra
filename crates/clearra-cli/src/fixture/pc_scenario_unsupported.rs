use clearra_app::ScenarioAppExpected;
use clearra_validation::diagnostic::diagnostic_report::DiagnosticReport;

use crate::fixture::ScenarioFixtureExpected;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PcScenarioUnsupportedVerifier;

impl PcScenarioUnsupportedVerifier {
    pub fn verify_validation(
        expected: &ScenarioFixtureExpected,
        report: &DiagnosticReport,
    ) -> Result<Vec<(String, String)>, String> {
        ScenarioAppExpected::new(expected.solution_exists(), expected.count_complete())
            .with_expected_total_solution_count(expected.expected_total_solution_count())
            .with_unsupported(
                expected.unsupported(),
                expected.unsupported_reason().map(ToOwned::to_owned),
            )
            .verify_validation(report)
    }
}
impl PcScenarioUnsupportedVerifier {
    pub fn verify_search(
        expected: &ScenarioFixtureExpected,
        result_fields: &[(String, String)],
    ) -> Result<Vec<(String, String)>, String> {
        let actual_reason =
            field_value(result_fields, "search_unsupported_reason").unwrap_or("none");
        if actual_reason == "none" {
            return Err("fixture expected unsupported but scenario search completed".to_owned());
        }
        if let Some(expected_reason) = expected.unsupported_reason() {
            if actual_reason != expected_reason {
                return Err(format!(
                    "unsupported_reason expected {expected_reason} but actual {actual_reason}"
                ));
            }
        }

        Ok(expected_unsupported_fields(expected, actual_reason))
    }
}
impl PcScenarioUnsupportedVerifier {
    pub fn validation_fields(report: &DiagnosticReport) -> Vec<(String, String)> {
        clearra_app::commands::scenario_validation_fields(report)
    }
}

fn expected_unsupported_fields(
    expected: &ScenarioFixtureExpected,
    actual_reason: &str,
) -> Vec<(String, String)> {
    vec![
        ("expected_checked".to_owned(), "true".to_owned()),
        ("expected_match".to_owned(), "true".to_owned()),
        (
            "expected_solution_exists".to_owned(),
            expected.solution_exists().to_string(),
        ),
        (
            "expected_total_solution_count".to_owned(),
            expected_total_solution_count_label(expected.expected_total_solution_count()),
        ),
        (
            "expected_count_complete".to_owned(),
            expected
                .count_complete()
                .map(|value| value.to_string())
                .unwrap_or_else(|| "none".to_owned()),
        ),
        ("expected_unsupported".to_owned(), "true".to_owned()),
        (
            "expected_unsupported_reason".to_owned(),
            expected
                .unsupported_reason()
                .unwrap_or("any_search_unsupported")
                .to_owned(),
        ),
        ("actual_unsupported".to_owned(), "true".to_owned()),
        ("unsupported_stage".to_owned(), "search".to_owned()),
        (
            "actual_unsupported_reason".to_owned(),
            actual_reason.to_owned(),
        ),
        (
            "status".to_owned(),
            "scenario-unsupported-expected".to_owned(),
        ),
    ]
}

pub(crate) fn field_value<'a>(fields: &'a [(String, String)], key: &str) -> Option<&'a str> {
    fields
        .iter()
        .find_map(|(field_key, value)| (field_key == key).then_some(value.as_str()))
}

pub(crate) fn expected_total_solution_count_label(expected: Option<usize>) -> String {
    expected
        .map(|value| value.to_string())
        .unwrap_or_else(|| "none".to_owned())
}
